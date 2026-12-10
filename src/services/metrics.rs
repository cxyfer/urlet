//! Lightweight in-memory Prometheus metrics registry.
//!
//! All hot-path updates are lock-free `Relaxed` atomics with zero external
//! dependencies. Database gauges are queried on scrape and rendered alongside
//! the in-memory counters in Prometheus text exposition format 0.0.4.

use std::fmt::Write;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Fixed histogram bucket upper bounds (seconds) for redirect handling latency.
const REDIRECT_BUCKETS: &[(&str, f64)] = &[
    ("0.0005", 0.0005),
    ("0.001", 0.001),
    ("0.0025", 0.0025),
    ("0.005", 0.005),
    ("0.01", 0.01),
    ("0.025", 0.025),
    ("0.05", 0.05),
    ("0.1", 0.1),
    ("0.25", 0.25),
    ("0.5", 0.5),
    ("1.0", 1.0),
];

/// Outcome of a `GET /{slug}` redirect request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectOutcome {
    Redirect,
    Splash,
    Password,
    Gone,
    NotFound,
}

/// Live database gauges collected at scrape time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbMetricsSnapshot {
    pub up: bool,
    pub urls_active: i64,
    pub urls_total: i64,
    pub users_total: i64,
}

/// Process-wide in-memory metrics state.
pub struct Metrics {
    started_at: Instant,

    redirects_redirect: AtomicU64,
    redirects_splash: AtomicU64,
    redirects_password: AtomicU64,
    redirects_gone: AtomicU64,
    redirects_not_found: AtomicU64,

    // Non-cumulative bucket counts; summed monotonically during render so
    // `bucket[i] <= bucket[i+1] <= +Inf == _count` always holds.
    redirect_buckets: [AtomicU64; REDIRECT_BUCKETS.len()],
    redirect_bucket_overflow: AtomicU64,
    redirect_duration_sum_nanos: AtomicU64,

    http_2xx: AtomicU64,
    http_3xx: AtomicU64,
    http_4xx: AtomicU64,
    http_5xx: AtomicU64,

    click_queue_dropped: AtomicU64,
    maintenance_last_success_unix: AtomicI64,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            redirects_redirect: AtomicU64::new(0),
            redirects_splash: AtomicU64::new(0),
            redirects_password: AtomicU64::new(0),
            redirects_gone: AtomicU64::new(0),
            redirects_not_found: AtomicU64::new(0),
            redirect_buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            redirect_bucket_overflow: AtomicU64::new(0),
            redirect_duration_sum_nanos: AtomicU64::new(0),
            http_2xx: AtomicU64::new(0),
            http_3xx: AtomicU64::new(0),
            http_4xx: AtomicU64::new(0),
            http_5xx: AtomicU64::new(0),
            click_queue_dropped: AtomicU64::new(0),
            maintenance_last_success_unix: AtomicI64::new(0),
        }
    }

    /// Record a `GET /{slug}` outcome and its handling duration.
    pub fn record_redirect(&self, outcome: RedirectOutcome, duration: Duration) {
        let counter = match outcome {
            RedirectOutcome::Redirect => &self.redirects_redirect,
            RedirectOutcome::Splash => &self.redirects_splash,
            RedirectOutcome::Password => &self.redirects_password,
            RedirectOutcome::Gone => &self.redirects_gone,
            RedirectOutcome::NotFound => &self.redirects_not_found,
        };
        counter.fetch_add(1, Ordering::Relaxed);

        let secs = duration.as_secs_f64();
        match REDIRECT_BUCKETS
            .iter()
            .position(|&(_, bound)| secs <= bound)
        {
            Some(index) => {
                self.redirect_buckets[index].fetch_add(1, Ordering::Relaxed);
            }
            None => {
                self.redirect_bucket_overflow
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        let nanos = duration.as_nanos().min(u64::MAX as u128) as u64;
        self.redirect_duration_sum_nanos
            .fetch_add(nanos, Ordering::Relaxed);
    }

    /// Record an HTTP response status code by status class (`2xx`..`5xx`).
    pub fn record_http_status(&self, status: u16) {
        let counter = match status {
            200..=299 => &self.http_2xx,
            300..=399 => &self.http_3xx,
            400..=499 => &self.http_4xx,
            500..=599 => &self.http_5xx,
            _ => return,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Record a click dropped because the background writer queue was full.
    pub fn record_click_dropped(&self) {
        self.click_queue_dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Record the Unix timestamp (seconds) of the last successful maintenance pass.
    pub fn record_maintenance_success(&self, unix_seconds: i64) {
        self.maintenance_last_success_unix
            .store(unix_seconds.max(0), Ordering::Relaxed);
    }

    /// Render all metrics in Prometheus text exposition format 0.0.4.
    pub fn render(&self, db: DbMetricsSnapshot) -> String {
        self.render_with_queue(db, 0)
    }

    /// Render all metrics including the live background click queue depth.
    pub fn render_with_queue(&self, db: DbMetricsSnapshot, click_queue_depth: usize) -> String {
        let mut out = String::with_capacity(2048);

        // Redirect outcome counter
        let _ = writeln!(
            out,
            "# HELP urlet_redirects_total Total number of short-link redirect requests by outcome."
        );
        let _ = writeln!(out, "# TYPE urlet_redirects_total counter");
        let _ = writeln!(
            out,
            "urlet_redirects_total{{outcome=\"redirect\"}} {}",
            self.redirects_redirect.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_redirects_total{{outcome=\"splash\"}} {}",
            self.redirects_splash.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_redirects_total{{outcome=\"password\"}} {}",
            self.redirects_password.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_redirects_total{{outcome=\"gone\"}} {}",
            self.redirects_gone.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_redirects_total{{outcome=\"not_found\"}} {}",
            self.redirects_not_found.load(Ordering::Relaxed)
        );

        // Redirect latency histogram
        let _ = writeln!(
            out,
            "# HELP urlet_redirect_duration_seconds Handling duration of short-link redirect requests in seconds."
        );
        let _ = writeln!(out, "# TYPE urlet_redirect_duration_seconds histogram");
        let mut cumulative = 0u64;
        let mut prev_bound = 0.0_f64;
        for ((label, bound), bucket) in REDIRECT_BUCKETS.iter().zip(self.redirect_buckets.iter()) {
            debug_assert!(
                *bound > prev_bound,
                "histogram bucket bounds must be strictly increasing"
            );
            prev_bound = *bound;
            let prev = cumulative;
            cumulative = cumulative.saturating_add(bucket.load(Ordering::Relaxed));
            debug_assert!(
                cumulative >= prev,
                "histogram cumulative buckets must be monotonic"
            );
            let _ = writeln!(
                out,
                "urlet_redirect_duration_seconds_bucket{{le=\"{label}\"}} {cumulative}"
            );
        }
        let prev = cumulative;
        cumulative =
            cumulative.saturating_add(self.redirect_bucket_overflow.load(Ordering::Relaxed));
        debug_assert!(
            cumulative >= prev,
            "+Inf histogram bucket must be >= final finite bucket"
        );
        let _ = writeln!(
            out,
            "urlet_redirect_duration_seconds_bucket{{le=\"+Inf\"}} {cumulative}"
        );
        let sum_secs =
            self.redirect_duration_sum_nanos.load(Ordering::Relaxed) as f64 / 1_000_000_000.0;
        let _ = writeln!(out, "urlet_redirect_duration_seconds_sum {sum_secs}");
        let _ = writeln!(out, "urlet_redirect_duration_seconds_count {cumulative}");

        // HTTP status class counter
        let _ = writeln!(
            out,
            "# HELP urlet_http_requests_total Total number of HTTP responses by status class."
        );
        let _ = writeln!(out, "# TYPE urlet_http_requests_total counter");
        let _ = writeln!(
            out,
            "urlet_http_requests_total{{class=\"2xx\"}} {}",
            self.http_2xx.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_http_requests_total{{class=\"3xx\"}} {}",
            self.http_3xx.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_http_requests_total{{class=\"4xx\"}} {}",
            self.http_4xx.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "urlet_http_requests_total{{class=\"5xx\"}} {}",
            self.http_5xx.load(Ordering::Relaxed)
        );

        // Uptime gauge
        let _ = writeln!(
            out,
            "# HELP urlet_uptime_seconds Process uptime in seconds."
        );
        let _ = writeln!(out, "# TYPE urlet_uptime_seconds gauge");
        let _ = writeln!(
            out,
            "urlet_uptime_seconds {}",
            self.started_at.elapsed().as_secs()
        );

        // Background click queue and maintenance telemetry
        let _ = writeln!(
            out,
            "# HELP urlet_click_queue_depth Current number of clicks queued for asynchronous persistence."
        );
        let _ = writeln!(out, "# TYPE urlet_click_queue_depth gauge");
        let _ = writeln!(out, "urlet_click_queue_depth {click_queue_depth}");

        let _ = writeln!(
            out,
            "# HELP urlet_click_queue_dropped_total Total number of clicks dropped because the queue was full."
        );
        let _ = writeln!(out, "# TYPE urlet_click_queue_dropped_total counter");
        let _ = writeln!(
            out,
            "urlet_click_queue_dropped_total {}",
            self.click_queue_dropped.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP urlet_maintenance_last_success_timestamp_seconds Unix timestamp of the last successful background maintenance pass (0 if not yet run)."
        );
        let _ = writeln!(
            out,
            "# TYPE urlet_maintenance_last_success_timestamp_seconds gauge"
        );
        let _ = writeln!(
            out,
            "urlet_maintenance_last_success_timestamp_seconds {}",
            self.maintenance_last_success_unix.load(Ordering::Relaxed)
        );

        // Database gauges
        let _ = writeln!(
            out,
            "# HELP urlet_db_up Whether the database responded to the scrape query (1 = up, 0 = down)."
        );
        let _ = writeln!(out, "# TYPE urlet_db_up gauge");
        let _ = writeln!(out, "urlet_db_up {}", if db.up { 1 } else { 0 });

        if db.up {
            let _ = writeln!(
                out,
                "# HELP urlet_urls_active Number of currently reachable short links."
            );
            let _ = writeln!(out, "# TYPE urlet_urls_active gauge");
            let _ = writeln!(out, "urlet_urls_active {}", db.urls_active);

            let _ = writeln!(
                out,
                "# HELP urlet_urls_total Total number of non-deleted short links."
            );
            let _ = writeln!(out, "# TYPE urlet_urls_total gauge");
            let _ = writeln!(out, "urlet_urls_total {}", db.urls_total);

            let _ = writeln!(
                out,
                "# HELP urlet_users_total Total number of non-system user accounts."
            );
            let _ = writeln!(out, "# TYPE urlet_users_total gauge");
            let _ = writeln!(out, "urlet_users_total {}", db.users_total);
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counters_histogram_and_db_gauges() {
        let metrics = Metrics::new();
        metrics.record_redirect(RedirectOutcome::Redirect, Duration::from_micros(400));
        metrics.record_redirect(RedirectOutcome::Splash, Duration::from_millis(12));
        metrics.record_redirect(RedirectOutcome::Password, Duration::from_millis(600));
        metrics.record_redirect(RedirectOutcome::Gone, Duration::from_secs(2));
        metrics.record_redirect(RedirectOutcome::NotFound, Duration::from_micros(900));

        metrics.record_http_status(200);
        metrics.record_http_status(302);
        metrics.record_http_status(404);
        metrics.record_http_status(503);
        metrics.record_http_status(101); // ignored

        let body = metrics.render(DbMetricsSnapshot {
            up: true,
            urls_active: 5,
            urls_total: 8,
            users_total: 2,
        });

        assert!(body.contains("urlet_redirects_total{outcome=\"redirect\"} 1\n"));
        assert!(body.contains("urlet_redirects_total{outcome=\"splash\"} 1\n"));
        assert!(body.contains("urlet_redirects_total{outcome=\"password\"} 1\n"));
        assert!(body.contains("urlet_redirects_total{outcome=\"gone\"} 1\n"));
        assert!(body.contains("urlet_redirects_total{outcome=\"not_found\"} 1\n"));

        // 400us <= 0.0005 (1), 900us <= 0.001 (2), 12ms <= 0.025 (3),
        // 600ms <= 1.0 (4), 2s -> +Inf (5).
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"0.0005\"} 1\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"0.001\"} 2\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"0.01\"} 2\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"0.025\"} 3\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"0.5\"} 3\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"1.0\"} 4\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_bucket{le=\"+Inf\"} 5\n"));
        assert!(body.contains("urlet_redirect_duration_seconds_count 5\n"));

        assert!(body.contains("urlet_http_requests_total{class=\"2xx\"} 1\n"));
        assert!(body.contains("urlet_http_requests_total{class=\"3xx\"} 1\n"));
        assert!(body.contains("urlet_http_requests_total{class=\"4xx\"} 1\n"));
        assert!(body.contains("urlet_http_requests_total{class=\"5xx\"} 1\n"));

        assert!(body.contains("urlet_db_up 1\n"));
        assert!(body.contains("urlet_urls_active 5\n"));
        assert!(body.contains("urlet_urls_total 8\n"));
        assert!(body.contains("urlet_users_total 2\n"));
    }

    #[test]
    fn omits_db_counts_when_db_is_down() {
        let metrics = Metrics::new();
        let body = metrics.render(DbMetricsSnapshot {
            up: false,
            urls_active: 0,
            urls_total: 0,
            users_total: 0,
        });
        assert!(body.contains("urlet_db_up 0\n"));
        assert!(!body.contains("urlet_urls_active"));
        assert!(!body.contains("urlet_urls_total"));
        assert!(!body.contains("urlet_users_total"));
    }

    #[test]
    fn renders_click_queue_and_maintenance_telemetry() {
        let metrics = Metrics::new();
        metrics.record_click_dropped();
        metrics.record_click_dropped();
        metrics.record_maintenance_success(-42);
        let clamped = metrics.render_with_queue(
            DbMetricsSnapshot {
                up: true,
                urls_active: 0,
                urls_total: 0,
                users_total: 0,
            },
            7,
        );
        assert!(clamped.contains("urlet_click_queue_depth 7\n"));
        assert!(clamped.contains("urlet_click_queue_dropped_total 2\n"));
        assert!(clamped.contains("urlet_maintenance_last_success_timestamp_seconds 0\n"));

        metrics.record_maintenance_success(1_700_000_000);
        let updated = metrics.render_with_queue(
            DbMetricsSnapshot {
                up: true,
                urls_active: 0,
                urls_total: 0,
                users_total: 0,
            },
            0,
        );
        assert!(updated.contains("urlet_click_queue_depth 0\n"));
        assert!(updated.contains("urlet_maintenance_last_success_timestamp_seconds 1700000000\n"));
    }
}
