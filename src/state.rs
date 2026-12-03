//! Shared application state handed to every handler.

use crate::db::Pool;
use std::sync::Arc;

use time::OffsetDateTime;

use crate::config::Config;
use crate::services::click::ClickRecorder;
use crate::services::domains::DomainRegistry;
use crate::services::metrics::Metrics;
use crate::services::ratelimit::Limiters;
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
    pub started_at: OffsetDateTime,
}

impl AppState {
    pub fn new(config: Config, db: Pool, settings: Settings) -> Self {
        let config = Arc::new(config);
        let settings = Arc::new(settings);
        let domains = Arc::new(DomainRegistry::new(&config.base_host));
        let themes = Arc::new(ThemeRegistry::new());
        let clicks = ClickRecorder::start(
            db.clone(),
            config.clone(),
            settings.clone(),
            domains.clone(),
            crate::services::click::QUEUE_CAPACITY,
        );
        Self {
            config,
            db,
            settings,
            domains,
            themes,
            limiters: Arc::new(Limiters::new()),
            metrics: Arc::new(Metrics::new()),
            clicks,
            started_at: OffsetDateTime::now_utc(),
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
        (OffsetDateTime::now_utc() - self.started_at)
            .whole_seconds()
            .max(0)
    }
}
