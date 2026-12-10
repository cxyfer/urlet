//! Pure domain value types, constants and formatting primitives.
//!
//! This module sits at the bottom of the dependency DAG
//! (`routes -> services -> db -> model`): it never imports `db`, `services`,
//! `routes`, `middleware` or `state` (enforced by `tests/architecture.rs`).

pub mod link;
pub mod rules;
pub mod runtime;
pub mod theme;
pub mod time;

pub use link::{
    LinkStatus, RedirectMode, RedirectModePolicy, RedirectType, SplashDelay, ValidSlug,
    ValidatedTargetUrl,
};
pub use runtime::{Clock, ManualClock, RngSource, SeededRng, SystemClock, SystemRng};
pub use theme::ThemeAppearance;
