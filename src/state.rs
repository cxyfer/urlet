//! Shared application state handed to every handler.

use crate::db::Pool;
use std::sync::Arc;

use time::OffsetDateTime;

use crate::config::Config;
use crate::model::{Clock, RngSource, SystemClock, SystemRng};
use crate::services::click::ClickRecorder;
use crate::services::domains::DomainRegistry;
use crate::services::metrics::Metrics;
use crate::services::ratelimit::{Limiters, MAX_BUCKETS};
use crate::services::settings::Settings;
use crate::services::theme::ThemeRegistry;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: crate::db::Pool,
    pub settings: Arc<Settings>,
    pub domains: Arc<DomainRegistry>,
    /// Administrator's theme choices, cached for the request path.
    pub themes: Arc<ThemeRegistry>,
    /// In-memory rate limiters, one per purpose.
    pub limiters: Arc<Limiters>,
    /// In-memory Prometheus metrics counters and histograms.
    pub metrics: Arc<Metrics>,
    pub clicks: ClickRecorder,
    /// Wall and monotonic clock (injectable in tests for deterministic replay).
    pub clock: Arc<dyn Clock>,
    /// Randomness source (injectable in tests for deterministic replay).
    pub rng: Arc<dyn RngSource>,
    pub started_at: OffsetDateTime,
}

impl AppState {
    pub fn new(config: Config, db: Pool, settings: Settings) -> Self {
        Self::with_runtime(
            config,
            db,
            settings,
            Arc::new(SystemClock::new()),
            Arc::new(SystemRng::new()),
        )
    }

    /// Construct application state with explicit [`Clock`] and [`RngSource`]
    /// implementations (used by deterministic integration tests).
    pub fn with_runtime(
        config: Config,
        db: Pool,
        settings: Settings,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn RngSource>,
    ) -> Self {
        let config = Arc::new(config);
        let settings = Arc::new(settings);
        let domains = Arc::new(DomainRegistry::new(&config.base_host));
        let themes = Arc::new(ThemeRegistry::new());
        let metrics = Arc::new(Metrics::new());
        let clicks = ClickRecorder::start_with_metrics(
            db.clone(),
            config.clone(),
            settings.clone(),
            domains.clone(),
            crate::services::click::QUEUE_CAPACITY,
            metrics.clone(),
        );
        let started_at = clock.now_utc();
        let limiters = Arc::new(Limiters::with_clock(MAX_BUCKETS, clock.clone()));
        Self {
            config,
            db,
            settings,
            domains,
            themes,
            limiters,
            metrics,
            clicks,
            clock,
            rng,
            started_at,
        }
    }

    /// Hostname of a link's domain, falling back to the canonical host for
    /// legacy rows that somehow carry an unknown id.
    pub fn domain_hostname(&self, domain_id: i64) -> String {
        self.domains
            .hostname(domain_id)
            .unwrap_or_else(|| self.config.base_host.clone())
    }

    pub fn uptime_seconds(&self) -> i64 {
        (self.clock.now_utc() - self.started_at)
            .whole_seconds()
            .max(0)
    }
}
