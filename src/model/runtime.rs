//! Injectable wall-clock, monotonic-clock and RNG abstractions
//! (docs/RELIABILITY.md, Layer 5).
//!
//! Production code uses [`SystemClock`] and [`SystemRng`]; tests can inject
//! [`ManualClock`] and [`SeededRng`] through `AppState::with_runtime` to drive
//! rate-limit refills, uptime calculations and slug generation deterministically
//! without sleeping.

use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};
use time::OffsetDateTime;

/// Clock abstraction providing UTC wall time, `jiff::Timestamp` and a monotonic
/// instant suitable for rate limiters and elapsed-time measurement.
pub trait Clock: Send + Sync + fmt::Debug {
    fn now_utc(&self) -> OffsetDateTime;

    fn now_timestamp(&self) -> Timestamp {
        let utc = self.now_utc();
        Timestamp::new(utc.unix_timestamp(), utc.nanosecond() as i32)
            .unwrap_or_else(|_| Timestamp::now())
    }

    fn monotonic_instant(&self) -> Instant;

    fn now_iso(&self) -> String {
        crate::model::time::to_iso(self.now_utc())
    }
}

/// Production clock backed by the operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl SystemClock {
    pub const fn new() -> Self {
        Self
    }
}

impl Clock for SystemClock {
    fn now_utc(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn now_timestamp(&self) -> Timestamp {
        Timestamp::now()
    }

    fn monotonic_instant(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Debug)]
struct ManualClockState {
    wall: OffsetDateTime,
    origin: Instant,
    elapsed: Duration,
}

/// Deterministic controllable clock for tests and simulation replay.
#[derive(Debug)]
pub struct ManualClock {
    state: Mutex<ManualClockState>,
}

impl ManualClock {
    /// Start a manual clock at a fixed UTC instant.
    pub fn new(start: OffsetDateTime) -> Self {
        Self {
            state: Mutex::new(ManualClockState {
                wall: start,
                origin: Instant::now(),
                elapsed: Duration::ZERO,
            }),
        }
    }

    /// Start a manual clock anchored at the current UTC time.
    pub fn at_now() -> Self {
        Self::new(OffsetDateTime::now_utc())
    }

    /// Advance both wall time and monotonic time by `delta`.
    pub fn advance(&self, delta: Duration) {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Ok(signed) = time::Duration::try_from(delta) {
            guard.wall += signed;
        }
        guard.elapsed = guard.elapsed.saturating_add(delta);
    }

    /// Jump wall time to `instant`; if `instant` is ahead of current wall time,
    /// advance monotonic time by the same delta.
    pub fn set(&self, instant: OffsetDateTime) {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let delta = instant - guard.wall;
        if delta > time::Duration::ZERO {
            if let Ok(unsigned) = Duration::try_from(delta) {
                guard.elapsed = guard.elapsed.saturating_add(unsigned);
            }
        }
        guard.wall = instant;
    }
}

impl Clock for ManualClock {
    fn now_utc(&self) -> OffsetDateTime {
        match self.state.lock() {
            Ok(guard) => guard.wall,
            Err(poisoned) => poisoned.into_inner().wall,
        }
    }

    fn monotonic_instant(&self) -> Instant {
        let guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.origin + guard.elapsed
    }
}

/// Randomness source abstraction for deterministic slug/token generation tests.
pub trait RngSource: Send + Sync + fmt::Debug {
    /// Uniform random index in `0..upper`. Caller must ensure `upper > 0`.
    fn gen_range_usize(&self, upper: usize) -> usize;

    /// Fill `dest` with random bytes.
    fn fill_bytes(&self, dest: &mut [u8]);
}

/// Production RNG backed by `rand::thread_rng()`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRng;

impl SystemRng {
    pub const fn new() -> Self {
        Self
    }
}

impl RngSource for SystemRng {
    fn gen_range_usize(&self, upper: usize) -> usize {
        rand::thread_rng().gen_range(0..upper)
    }

    fn fill_bytes(&self, dest: &mut [u8]) {
        rand::thread_rng().fill_bytes(dest);
    }
}

/// Deterministic seeded PRNG for reproducible tests and failure replay.
#[derive(Debug)]
pub struct SeededRng {
    inner: Mutex<StdRng>,
}

impl SeededRng {
    pub fn from_seed_u64(seed: u64) -> Self {
        Self {
            inner: Mutex::new(StdRng::seed_from_u64(seed)),
        }
    }
}

impl RngSource for SeededRng {
    fn gen_range_usize(&self, upper: usize) -> usize {
        let mut guard = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.gen_range(0..upper)
    }

    fn fill_bytes(&self, dest: &mut [u8]) {
        let mut guard = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.fill_bytes(dest);
    }
}
