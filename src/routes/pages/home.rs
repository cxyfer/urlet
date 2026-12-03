//! Landing pages: the canonical entry point and the small page shown on extra
//! (redirect-only) domains.
//!
//! The canonical page is rendered for anonymous and signed-in visitors alike,
//! so it carries the brand, the language switcher, the two entry points into
//! `/app` and — when the administrator allows it — the public shortener. The
//! page stays cheap: the domain list comes from the in-memory registry and the
//! form is only built when somebody is actually allowed to use it.

use askama::Template;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::db::domains;
use crate::db::urls::{self, UrlState};
use crate::error::AppError;
use crate::i18n::{self, Lang};
use crate::middleware::auth::{CurrentUser, MaybeUser};
use crate::middleware::domain::HostContext;
use crate::routes::no_store;
use crate::routes::pages::link_form::LinkForm;
use crate::routes::pages::{captcha_widget, flash_from_query, Flash};
use crate::services::captcha::CaptchaWidget;
use crate::services::domains::{self as domain_service};
use crate::services::public_urls;
use crate::services::theme::ThemeView;
use crate::state::AppState;
use crate::themed_page;

/// Query string of `GET /`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HomeQuery {
    /// Slug of the link the public form just created.
    #[serde(default)]
    pub shortened: Option<String>,
    /// Domain the created link lives on; absent means the site default.
    #[serde(default)]
    pub domain: Option<String>,
    /// Flash codes, understood by [`flash_from_query`].
    #[serde(default)]
    pub ok: Option<String>,
    #[serde(default)]
    pub err: Option<String>,
}

/// Number of feature cards every landing template renders.
///
/// The templates print this instead of a literal, and the catalogue test in
/// `tests/i18n.rs` keeps it in step with `landing.feature.*`, so the index a
/// visitor reads cannot drift away from the copy it indexes.
pub const LANDING_FEATURES: usize = 6;

/// The public shortener as the landing page renders it.
#[derive(Debug)]
pub struct ShortenView {
    /// Whether the form is rendered at all: false when the access level does
    /// not include this visitor.
    pub show: bool,
    /// The short URL of the link that was just created, if any.
    pub result: Option<String>,
    /// 僅對受限的未登入訪客顯示，避免提交前猜測允許哪些目標。
    pub guest_allowlist: Option<Vec<String>>,
}

/// `templates/landing.html`
#[derive(Debug)]
pub struct LandingPage {
    pub site_name: String,
    pub site_tagline: Option<String>,
    pub lang: Lang,
    /// `true` when the visitor already holds a session.
    pub signed_in: bool,
    /// Label of the signed-in account; empty for anonymous visitors.
    pub email: String,
    pub theme: ThemeView,
    /// Error or success banner of a public form submission.
    pub flash: Option<Flash>,
    /// Bot protection widget of the public form, when the flow is protected.
    pub captcha: Option<CaptchaWidget>,
    /// The public shortener (see [`ShortenView`]).
    pub shorten: ShortenView,
    /// The public form, with the optional inputs the administrator enabled.
    pub link_form: LinkForm,
    /// Build version from `Cargo.toml`; the readouts print it, nothing else.
    pub version: &'static str,
    /// Feature cards on this page (see [`LANDING_FEATURES`]).
    pub feature_count: usize,
    /// Server clock, refreshed on every request; `None` when the administrator
    /// set `landing_clock=off`.
    pub clock: Option<crate::services::clock::Reading>,
    /// Calendar year in the public zone, for the labels that print one.
    pub year: String,
    /// Compact process uptime. It says nothing about where the host is, so it
    /// stays visible whichever clock policy is in force.
    pub uptime: String,
}

themed_page!(landing_templates, LandingView, LandingPage,
    Verdant => "landing.html",
    Aurora => "themes/aurora/landing.html",
    Paper => "themes/paper/landing.html",
    Signal => "themes/signal/landing.html",
    Gilded => "themes/gilded/landing.html",
    Swiss => "themes/swiss/landing.html",
);

/// `templates/short_landing.html`
#[derive(Debug)]
pub struct ShortLandingPage {
    pub site_name: String,
    pub canonical_url: String,
    pub lang: Lang,
    pub theme: ThemeView,
}

themed_page!(short_landing_templates, ShortLandingView, ShortLandingPage,
    Verdant => "short_landing.html",
    Aurora => "themes/aurora/short_landing.html",
    Paper => "themes/paper/short_landing.html",
    Signal => "themes/signal/short_landing.html",
    Gilded => "themes/gilded/short_landing.html",
    Swiss => "themes/swiss/short_landing.html",
);

/// `GET /` — the public landing page.
///
/// Always answers `200`: the top bar and the hero adapt to the session, so
/// there is no reason to bounce anyone to `/app` or the login screen. On an
/// extra domain it renders the redirect-only landing page instead. When the
/// access level allows the visitor to create a link, the page also carries the
/// public shortener and the result of the last submission.
pub async fn home(
    State(state): State<AppState>,
    MaybeUser(current): MaybeUser,
    Extension(host): Extension<HostContext>,
    Query(query): Query<HomeQuery>,
) -> Result<Response, AppError> {
    if !host.canonical {
        let page = ShortLandingPage {
            site_name: state.settings.site_name(),
            canonical_url: state.config.base_url.clone(),
            lang: i18n::current(),
            theme: crate::services::theme::current(),
        }
        .themed();
        let mut response = no_store(render(page)?);
        response
            .headers_mut()
            .insert("x-robots-tag", HeaderValue::from_static("noindex"));
        return Ok(response);
    }

    render_landing(&state, current.as_ref(), &query, StatusCode::OK, |_| {}).await
}

/// Render the canonical landing page, optionally adjusting the public form (used on 422 rejections).
pub(crate) async fn render_landing(
    state: &AppState,
    current: Option<&CurrentUser>,
    query: &HomeQuery,
    status: StatusCode,
    adjust: impl FnOnce(&mut LinkForm),
) -> Result<Response, AppError> {
    let (signed_in, email) = match current {
        Some(current) => (true, current.user.label().to_string()),
        None => (false, String::new()),
    };
    let theme = match current {
        Some(current) => crate::services::theme::for_user(&state.settings, &current.user),
        None => crate::services::theme::current(),
    };

    let anonymous = current.is_none();
    let allowed = public_urls::access(&state.settings).allows(current.map(|current| &current.user));
    let mut fields = state.settings.public_fields();
    if let Some(current) = current {
        // A signed-in visitor's group can narrow the public field set further;
        // the service refuses those fields anyway, so offering them would only
        // produce a rejected submission.
        let limits =
            crate::services::limits::effective(&state.db, &state.settings, &current.user).await?;
        fields.slug &= limits.allow_custom_slug;
        fields.tags &= limits.allow_tags;
        fields.password &= limits.allow_password;
        fields.expiry &= limits.allow_expiry;
        fields.max_clicks &= limits.allow_max_clicks;
        fields.domain &= limits.allow_domain_selection;
        // A locked redirect-mode policy is applied by the service; the form
        // would only be able to offer the one mode it allows.
        fields.redirect &= limits.redirect_mode_policy
            == crate::services::redirect_mode::RedirectModePolicy::Choice;
    }
    let domains = match (current, fields.domain) {
        (_, false) => Vec::new(),
        // A signed-in account sees the domains its group allows; a visitor gets
        // the site-wide list, which is what the ungrouped Guest account sees.
        (Some(current), true) => {
            crate::services::domain_policy::effective(&state.db, &current.user)
                .await?
                .options(&state.domains)
        }
        (None, true) => state.domains.active_options(),
    };
    let captcha = if allowed {
        public_urls::guard_flow(&state.settings, anonymous)
            .and_then(|flow| captcha_widget(state, flow))
    } else {
        None
    };
    // The result is resolved only for a visitor who may use the form at all:
    // otherwise `/?shortened=` would be a free "does this slug exist" oracle on
    // an instance whose public shortener is closed.
    let result = if allowed {
        created_short_url(state, query).await
    } else {
        None
    };

    let clock_mode = state.settings.landing_clock();
    let public_zone = crate::services::clock::landing_zone(clock_mode, &state.config.timezone);
    let branding = state.settings.branding();
    let page = LandingPage {
        site_name: branding.site_name,
        site_tagline: branding.site_tagline,
        lang: i18n::current(),
        signed_in,
        email,
        theme,
        flash: flash_from_query(query.ok.as_deref(), query.err.as_deref()),
        captcha,
        link_form: {
            let mut form = LinkForm::public(&fields, domains);
            adjust(&mut form);
            form
        },
        // Real readouts only: the build version, the number of feature cards
        // this page actually renders, and the server clock. Everything else
        // that looks like an instrument is marked as illustrative.
        version: crate::VERSION,
        feature_count: LANDING_FEATURES,
        clock: crate::services::clock::for_landing(clock_mode, &state.config.timezone),
        year: crate::services::clock::year(&public_zone),
        uptime: crate::services::clock::format_uptime(state.uptime_seconds()),
        shorten: ShortenView {
            show: allowed,
            result,
            guest_allowlist: (anonymous && state.settings.guest_allowlist_enabled()).then(|| {
                state
                    .settings
                    .guest_allowlist()
                    .lines()
                    .map(str::to_string)
                    .collect()
            }),
        },
    }
    .themed();
    let html = page
        .render()
        .map_err(|err| AppError::internal(format!("template error: {err}")))?;
    Ok(no_store((status, Html(html)).into_response()))
}

/// The short URL of the link the public form just created.
///
/// The query string only names the link; every value that is displayed is read
/// back from the database, so a hand-written `?shortened=` cannot make the page
/// print an arbitrary URL. The destination is never shown: the visitor has no
/// account, and the same page must not leak the target of a password-protected
/// link created by somebody else.
async fn created_short_url(state: &AppState, query: &HomeQuery) -> Option<String> {
    let slug = query.shortened.as_deref().map(str::trim)?;
    if slug.is_empty() {
        return None;
    }
    let domain = match query
        .domain
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => domain_service::find_active_by_input(&state.db, raw)
            .await
            .ok()??,
        None => domains::active_default(&state.db).await.ok()??,
    };
    let url = urls::find_by_domain_slug(&state.db, domain.id, slug)
        .await
        .ok()??;
    if matches!(url.state(), UrlState::Deleted | UrlState::Disabled) {
        return None;
    }
    Some(format!(
        "{}://{}/{}",
        state.config.base_scheme, domain.hostname, url.slug
    ))
}

fn render<T: Template>(page: T) -> Result<Response, AppError> {
    match page.render() {
        Ok(html) => Ok((StatusCode::OK, Html(html)).into_response()),
        Err(err) => Err(AppError::internal(format!("template error: {err}"))),
    }
}
