//! Click recording.
//!
//! Recording happens off the redirect path: the response is written first and
//! the work is queued for a single background writer.
//!
//! A single writer (instead of one task per click) matters for SQLite: writes
//! are serialised anyway, and concurrent writers starve the automatic WAL
//! checkpoint, which makes the `-wal` file grow without bound.

use crate::db::Pool;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::config::Config;
use crate::db::clicks::{self, NewClick};
pub use crate::db::clicks::{Click, ClickSummary, DailyStat, Dimension, DimensionCount};
use crate::services::domains::DomainRegistry;
use crate::services::metrics::Metrics;
use crate::services::settings::Settings;
use crate::services::{secret, time, ua};

/// Maximum number of queued clicks before new ones are dropped.
///
/// Analytics are best effort: dropping under extreme load is preferable to
/// growing the queue without bound or slowing redirects down.
pub const QUEUE_CAPACITY: usize = 10_000;

/// Everything needed to record one click.
#[derive(Debug, Clone)]
pub struct ClickInput {
    pub url_id: i64,
    pub ip_hash: Option<String>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    pub password_protected: bool,
}

/// Handle to the background click writer.
#[derive(Clone)]
pub struct ClickRecorder {
    sender: mpsc::Sender<ClickInput>,
    capacity: usize,
    metrics: Option<Arc<Metrics>>,
}

impl std::fmt::Debug for ClickRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClickRecorder")
            .field("capacity", &self.capacity)
            .field("queue_depth", &self.queue_depth())
            .finish()
    }
}

impl ClickRecorder {
    /// Start the writer task. It stops when every clone of the recorder is gone.
    pub fn start(
        pool: Pool,
        config: Arc<Config>,
        settings: Arc<Settings>,
        domains: Arc<DomainRegistry>,
        capacity: usize,
    ) -> Self {
        Self::start_inner(pool, config, settings, domains, capacity, None)
    }

    /// Start the writer task wired to `metrics` for drop telemetry.
    pub fn start_with_metrics(
        pool: Pool,
        config: Arc<Config>,
        settings: Arc<Settings>,
        domains: Arc<DomainRegistry>,
        capacity: usize,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self::start_inner(pool, config, settings, domains, capacity, Some(metrics))
    }

    fn start_inner(
        pool: Pool,
        config: Arc<Config>,
        settings: Arc<Settings>,
        domains: Arc<DomainRegistry>,
        capacity: usize,
        metrics: Option<Arc<Metrics>>,
    ) -> Self {
        let capacity = capacity.max(1);
        let (sender, mut receiver) = mpsc::channel::<ClickInput>(capacity);
        tokio::spawn(async move {
            while let Some(input) = receiver.recv().await {
                if !settings.analytics_enabled() {
                    continue;
                }
                if let Err(err) = record_inner(&pool, &config, &domains, &input).await {
                    tracing::warn!(error = %err, url_id = input.url_id, "click recording failed");
                }
            }
        });
        Self {
            sender,
            capacity,
            metrics,
        }
    }

    /// Approximate number of clicks currently waiting in the bounded channel.
    pub fn queue_depth(&self) -> usize {
        self.capacity.saturating_sub(self.sender.capacity())
    }

    /// Queue a click. Never blocks and never fails the caller.
    pub fn record(&self, input: ClickInput) {
        match self.sender.try_send(input) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(dropped)) => {
                if let Some(metrics) = &self.metrics {
                    metrics.record_click_dropped();
                }
                tracing::warn!(
                    url_id = dropped.url_id,
                    "click queue is full, dropping click"
                );
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                tracing::debug!("click writer stopped, dropping click");
            }
        }
    }
}

/// Record a click synchronously, swallowing errors.
///
/// Used by tests that want deterministic timing.
pub async fn record(
    pool: &Pool,
    config: &Config,
    domains: &DomainRegistry,
    analytics_enabled: bool,
    input: ClickInput,
) {
    if !analytics_enabled {
        return;
    }
    if let Err(err) = record_inner(pool, config, domains, &input).await {
        tracing::warn!(error = %err, url_id = input.url_id, "click recording failed");
    }
}

async fn record_inner(
    pool: &Pool,
    config: &Config,
    domains: &DomainRegistry,
    input: &ClickInput,
) -> Result<(), sqlx::Error> {
    let now = time::now();
    let clicked_at = time::to_iso(now);
    let day = time::to_day(now);

    let agent = ua::parse(input.user_agent.as_deref());
    // A link on one managed domain must not count as an external referrer when
    // the visitor came from another managed domain.
    let mut own_hosts: Vec<String> = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    own_hosts.push(config.base_host.clone());
    own_hosts.extend(domains.active_hosts());
    let own_hosts: Vec<&str> = own_hosts.iter().map(String::as_str).collect();
    let referrer_host = ua::referrer_host(input.referrer.as_deref(), &own_hosts);

    // The visitor hash rotates daily and never contains the raw address.
    let visitor_hash = input.ip_hash.as_ref().map(|ip_hash| {
        let material = format!(
            "{ip_hash}|{}|{}",
            input.user_agent.as_deref().unwrap_or(""),
            day
        );
        secret::hmac_hex(&config.secret, &material)
    });

    let is_unique = match &visitor_hash {
        Some(hash) => !clicks::visitor_seen(pool, input.url_id, hash).await?,
        None => true,
    };

    clicks::insert(
        pool,
        &NewClick {
            url_id: input.url_id,
            clicked_at: clicked_at.clone(),
            ip_hash: input.ip_hash.clone(),
            visitor_hash,
            user_agent: input
                .user_agent
                .as_deref()
                .map(|agent| agent.chars().take(512).collect()),
            referrer: input
                .referrer
                .as_deref()
                .map(|value| value.chars().take(512).collect()),
            referrer_host,
            device_type: agent.device_type.to_string(),
            browser: agent.browser.to_string(),
            os: agent.os.to_string(),
            is_bot: agent.is_bot,
            is_unique,
            password_protected: input.password_protected,
        },
    )
    .await?;

    clicks::bump_daily(pool, input.url_id, &day, is_unique, agent.is_bot).await?;
    clicks::bump_url_counters(pool, input.url_id, &clicked_at, is_unique).await?;
    Ok(())
}

/// Aggregated analytics payload for one short link.
#[derive(Debug, Clone)]
pub struct UrlAnalytics {
    pub summary: ClickSummary,
    pub series: Vec<DailyStat>,
    pub referrers: Vec<DimensionCount>,
    pub devices: Vec<DimensionCount>,
    pub browsers: Vec<DimensionCount>,
    pub operating_systems: Vec<DimensionCount>,
}

/// Load click summary, daily series and top dimension breakdowns for one link.
pub async fn analytics_for_url(
    pool: &Pool,
    url_id: i64,
    from_day: &str,
) -> crate::error::Result<UrlAnalytics> {
    let summary = clicks::summary_for_url(pool, url_id)
        .await
        .map_err(crate::error::AppError::from)?;
    let series = clicks::daily_series(pool, url_id, from_day)
        .await
        .map_err(crate::error::AppError::from)?;
    let referrers = clicks::breakdown_for_url(pool, url_id, Dimension::Referrer, 10)
        .await
        .map_err(crate::error::AppError::from)?;
    let devices = clicks::breakdown_for_url(pool, url_id, Dimension::Device, 10)
        .await
        .map_err(crate::error::AppError::from)?;
    let browsers = clicks::breakdown_for_url(pool, url_id, Dimension::Browser, 10)
        .await
        .map_err(crate::error::AppError::from)?;
    let operating_systems = clicks::breakdown_for_url(pool, url_id, Dimension::Os, 10)
        .await
        .map_err(crate::error::AppError::from)?;
    Ok(UrlAnalytics {
        summary,
        series,
        referrers,
        devices,
        browsers,
        operating_systems,
    })
}

/// Load a paginated slice and total count of raw click events for one link.
pub async fn recent_page_for_url(
    pool: &Pool,
    url_id: i64,
    limit: i64,
    offset: i64,
) -> crate::error::Result<(Vec<Click>, i64)> {
    let rows = clicks::recent_for_url(pool, url_id, limit, offset)
        .await
        .map_err(crate::error::AppError::from)?;
    let total = clicks::count_for_url(pool, url_id)
        .await
        .map_err(crate::error::AppError::from)?;
    Ok((rows, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_input_is_cloneable_for_spawning() {
        let input = ClickInput {
            url_id: 1,
            ip_hash: Some("hash".into()),
            user_agent: Some("curl/8".into()),
            referrer: None,
            password_protected: false,
        };
        let cloned = input.clone();
        assert_eq!(cloned.url_id, 1);
    }

    #[test]
    fn full_queue_tracks_depth_and_increments_drop_metric() {
        let (sender, mut receiver) = mpsc::channel::<ClickInput>(1);
        let metrics = Arc::new(Metrics::new());
        let recorder = ClickRecorder {
            sender,
            capacity: 1,
            metrics: Some(metrics.clone()),
        };

        let sample = ClickInput {
            url_id: 42,
            ip_hash: None,
            user_agent: None,
            referrer: None,
            password_protected: false,
        };

        assert_eq!(recorder.queue_depth(), 0);
        recorder.record(sample.clone());
        assert_eq!(recorder.queue_depth(), 1);

        // Channel is now full: second click must be dropped and counted.
        recorder.record(sample);
        assert_eq!(recorder.queue_depth(), 1);

        let rendered = metrics.render_with_queue(
            crate::services::metrics::DbMetricsSnapshot {
                up: true,
                urls_active: 0,
                urls_total: 0,
                users_total: 0,
            },
            recorder.queue_depth(),
        );
        assert!(rendered.contains("urlet_click_queue_depth 1\n"));
        assert!(rendered.contains("urlet_click_queue_dropped_total 1\n"));

        // Draining the queued entry restores depth to 0.
        assert!(receiver.try_recv().is_ok());
        assert_eq!(recorder.queue_depth(), 0);
    }
}
