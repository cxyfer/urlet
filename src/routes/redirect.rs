//! Public redirect routes: `GET /{slug}` and `POST /{slug}/unlock`.

use askama::Template;
use axum::extract::{Extension, Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::i18n;
use crate::middleware::auth::ClientInfo;
use crate::middleware::domain::HostContext;
use crate::routes::extract::Flexible;
use crate::services::click::ClickInput;
use crate::services::cookies;
use crate::services::metrics::RedirectOutcome;
use crate::services::redirect_mode::RedirectMode;
use crate::services::theme::{self, ThemeView};
use crate::services::url_preview;
use crate::services::urls::{self, Url, UrlState};
use crate::services::{password, target, unlock};
use crate::state::AppState;
use crate::themed_page;

/// Password prompt for a protected link.
#[derive(Debug)]
pub struct PasswordPage {
    pub site_name: String,
    pub slug: String,
    pub error: Option<String>,
    pub lang: i18n::Lang,
    pub theme: ThemeView,
}

themed_page!(link_password_templates, PasswordPageView, PasswordPage,
    Verdant => "link_password.html",
    Aurora => "themes/aurora/link_password.html",
    Paper => "themes/paper/link_password.html",
    Signal => "themes/signal/link_password.html",
    Gilded => "themes/gilded/link_password.html",
    Swiss => "themes/swiss/link_password.html",
);

/// 404/410 page for a link that cannot be followed.
#[derive(Debug)]
pub struct LinkErrorPage {
    pub site_name: String,
    pub status_code: u16,
    pub title: String,
    pub message: String,
    pub lang: i18n::Lang,
    pub theme: ThemeView,
}

themed_page!(link_error_templates, LinkErrorPageView, LinkErrorPage,
    Verdant => "link_error.html",
    Aurora => "themes/aurora/link_error.html",
    Paper => "themes/paper/link_error.html",
    Signal => "themes/signal/link_error.html",
    Gilded => "themes/gilded/link_error.html",
    Swiss => "themes/swiss/link_error.html",
);

/// Splash/interstitial page shown before the destination.
#[derive(Debug)]
pub struct SplashPage {
    pub site_name: String,
    /// Custom heading, or the localised default.
    pub heading: String,
    /// Custom message, or the localised default.
    pub message: String,
    pub target_url: String,
    /// Host of the destination, shown so the visitor knows where they are going.
    pub destination_host: String,
    pub delay_seconds: i64,
    /// Localised "Redirecting in N seconds…" line.
    pub countdown: String,
    pub lang: i18n::Lang,
    pub theme: ThemeView,
}

themed_page!(link_splash_templates, SplashPageView, SplashPage,
    Verdant => "link_splash.html",
    Aurora => "themes/aurora/link_splash.html",
    Paper => "themes/paper/link_splash.html",
    Signal => "themes/signal/link_splash.html",
    Gilded => "themes/gilded/link_splash.html",
    Swiss => "themes/swiss/link_splash.html",
);

#[derive(Debug, Deserialize)]
pub struct UnlockPayload {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct UnlockResponse {
    pub ok: bool,
    pub redirect: String,
}

#[derive(Template)]
#[template(path = "link_preview.html")]
struct SocialPreviewPage {
    title: String,
    description: String,
    image_url: String,
    short_url: String,
    site_name: String,
}

/// 讓快取分開處理爬蟲與真人回應，避免 HTML 與 HTTP redirect 混用。
pub async fn redirect(
    state: State<AppState>,
    client: ClientInfo,
    host: Extension<HostContext>,
    slug: Path<String>,
) -> Result<Response> {
    let started = std::time::Instant::now();
    let metrics = state.metrics.clone();
    let (mut response, outcome) = redirect_inner(state, client, host, slug).await?;
    metrics.record_redirect(outcome, started.elapsed());
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("User-Agent"));
    Ok(response)
}

/// `GET /{slug}`
async fn redirect_inner(
    State(state): State<AppState>,
    client: ClientInfo,
    Extension(host): Extension<HostContext>,
    Path(slug): Path<String>,
) -> Result<(Response, RedirectOutcome)> {
    let Some(domain) = host.domain.as_ref() else {
        return Ok((not_found_page(&state), RedirectOutcome::NotFound));
    };
    let Some(url) = urls::find_by_domain_slug(&state.db, domain.id, &slug).await? else {
        return Ok((not_found_page(&state), RedirectOutcome::NotFound));
    };

    match url.state() {
        UrlState::Deleted | UrlState::Disabled => {
            Ok((not_found_page(&state), RedirectOutcome::NotFound))
        }
        UrlState::Expired => Ok((
            gone_page(&state, "link.expired.title", "link.expired.message"),
            RedirectOutcome::Gone,
        )),
        UrlState::LimitReached => Ok((
            gone_page(&state, "link.expired.title", "link.limit.message"),
            RedirectOutcome::Gone,
        )),
        UrlState::Active => {
            let preview = url_preview::find(&state.db, url.id).await?;
            if crate::services::ua::is_social_preview(client.user_agent.as_deref()) {
                if let Some(preview) = preview.as_ref() {
                    let page = SocialPreviewPage {
                        title: preview
                            .title
                            .clone()
                            .unwrap_or_else(|| state.settings.site_name()),
                        description: preview.description.clone().unwrap_or_default(),
                        image_url: crate::services::url_preview::public_image_url(
                            preview,
                            &state.config.base_url,
                            state.settings.preview_image_policy(),
                        )
                        .unwrap_or_default(),
                        short_url: format!(
                            "{}://{}/{}",
                            state.config.base_scheme, domain.hostname, url.slug
                        ),
                        site_name: state.settings.site_name(),
                    };
                    let html = page.render().map_err(AppError::internal)?;
                    return Ok((
                        crate::routes::no_store((StatusCode::OK, Html(html)).into_response()),
                        RedirectOutcome::Redirect,
                    ));
                }
            }
            let has_password = url.has_password();
            let unlocked =
                has_password && is_unlocked(&state, &client, &domain.hostname, &url.slug);
            if has_password && !unlocked {
                return Ok((
                    password_page(&state, &url.slug, None, StatusCode::OK),
                    RedirectOutcome::Password,
                ));
            }
            debug_assert!(
                !has_password || unlocked,
                "NoTargetLeakWhileLocked: redirect/splash must never execute for a locked link"
            );
            spawn_click(&state, &client, &url);
            // A password page is the only interstitial a protected link shows:
            // after a successful unlock the visitor goes straight to the target.
            if has_password {
                let response = redirect_response(&url);
                return Ok((
                    if preview.is_some() {
                        crate::routes::no_store(response)
                    } else {
                        response
                    },
                    RedirectOutcome::Redirect,
                ));
            }
            let (response, outcome) = match RedirectMode::from_db(&url.redirect_mode) {
                RedirectMode::Splash => (splash_page(&state, &url), RedirectOutcome::Splash),
                RedirectMode::Direct => (redirect_response(&url), RedirectOutcome::Redirect),
            };
            Ok((
                if preview.is_some() {
                    crate::routes::no_store(response)
                } else {
                    response
                },
                outcome,
            ))
        }
    }
}

/// `POST /{slug}/unlock`
pub async fn unlock_link(
    State(state): State<AppState>,
    client: ClientInfo,
    Extension(host): Extension<HostContext>,
    Path(slug): Path<String>,
    Flexible(payload): Flexible<UnlockPayload>,
) -> Result<Response> {
    let wants_json = client.wants_json();
    let Some(domain) = host.domain.as_ref() else {
        return Ok(not_found_page(&state));
    };
    // Reject impossible slugs before they reach the database.
    if slug.len() > crate::services::slug::MAX_LEN {
        return Ok(not_found_page(&state));
    }

    let Some(url) = urls::find_by_domain_slug(&state.db, domain.id, &slug).await? else {
        return Ok(not_found_page(&state));
    };
    match url.state() {
        UrlState::Deleted | UrlState::Disabled => return Ok(not_found_page(&state)),
        UrlState::Expired => {
            return Ok(gone_page(
                &state,
                "link.expired.title",
                "link.expired.message",
            ))
        }
        UrlState::LimitReached => {
            return Ok(gone_page(
                &state,
                "link.expired.title",
                "link.limit.message",
            ))
        }
        UrlState::Active => {}
    }

    // A link without a password simply redirects.
    let Some(password_hash) = url.password_hash.as_deref().filter(|hash| !hash.is_empty()) else {
        return Ok(unlocked_response(&url, wants_json));
    };

    // Only an active, password protected link gets a bucket: unknown slugs
    // answer like any missing link and leave the limiter untouched.
    state
        .limiters
        .unlock
        .check(&format!("{}:{}", url.id, client.limiter_key()))
        .map_err(AppError::rate_limited)?;

    if !password::verify_async(payload.password.clone(), password_hash.to_string()).await {
        tracing::info!(slug = %url.slug, "failed unlock attempt");
        return if wants_json {
            Ok(
                crate::error::ApiError(AppError::unauthorized("incorrect password"))
                    .into_response(),
            )
        } else {
            Ok(password_page(
                &state,
                &url.slug,
                Some(i18n::current().t("link.password.incorrect")),
                StatusCode::UNAUTHORIZED,
            ))
        };
    }

    let token = unlock::issue(
        &state.config.secret,
        &domain.hostname,
        &url.slug,
        state.config.unlock_ttl_minutes,
    );
    let cookie = cookies::build(
        &unlock::cookie_name(&domain.hostname, &url.slug),
        &token,
        state.config.unlock_ttl_minutes * 60,
        client.secure,
    );

    let mut response = if wants_json {
        (
            StatusCode::OK,
            axum::Json(UnlockResponse {
                ok: true,
                redirect: format!("/{}", url.slug),
            }),
        )
            .into_response()
    } else {
        let location = format!("/{}", url.slug);
        let mut response = StatusCode::SEE_OTHER.into_response();
        if let Ok(value) = HeaderValue::from_str(&location) {
            response.headers_mut().insert(header::LOCATION, value);
        }
        response
    };

    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    Ok(response)
}

fn unlocked_response(url: &Url, wants_json: bool) -> Response {
    if wants_json {
        (
            StatusCode::OK,
            axum::Json(UnlockResponse {
                ok: true,
                redirect: format!("/{}", url.slug),
            }),
        )
            .into_response()
    } else {
        let mut response = StatusCode::SEE_OTHER.into_response();
        if let Ok(value) = HeaderValue::from_str(&format!("/{}", url.slug)) {
            response.headers_mut().insert(header::LOCATION, value);
        }
        response
    }
}

/// Does the request carry a valid unlock cookie for this slug?
fn is_unlocked(state: &AppState, client: &ClientInfo, domain: &str, slug: &str) -> bool {
    let name = unlock::cookie_name(domain, slug);
    match client.cookie(&name) {
        Some(token) => unlock::verify(&state.config.secret, domain, slug, token),
        None => false,
    }
}

/// Queue a click for the background writer.
fn spawn_click(state: &AppState, client: &ClientInfo, url: &Url) {
    if !state.settings.analytics_enabled() {
        return;
    }
    state.clicks.record(ClickInput {
        url_id: url.id,
        ip_hash: client.ip_hash.clone(),
        user_agent: client.user_agent.clone(),
        referrer: client.referrer.clone(),
        password_protected: url.has_password(),
    });
}

fn redirect_response(url: &Url) -> Response {
    let status = StatusCode::from_u16(url.redirect_type as u16).unwrap_or(StatusCode::FOUND);
    let mut response = status.into_response();
    if let Ok(value) = HeaderValue::from_str(&url.target_url) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    // Permanent redirects get a short private cache; temporary ones never cache
    // so click counts stay accurate.
    let cache = if matches!(url.redirect_type, 301 | 308) {
        "private, max-age=300"
    } else {
        "private, no-store"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn splash_page(state: &AppState, url: &Url) -> Response {
    let lang = i18n::current();
    let delay_seconds = url.splash_delay_seconds.clamp(
        crate::services::redirect_mode::MIN_DELAY,
        crate::services::redirect_mode::MAX_DELAY,
    );
    let heading = url
        .splash_title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| lang.t("link.splash.heading"))
        .to_string();
    let message = url
        .splash_message
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| lang.t("link.splash.body"))
        .to_string();
    let page = SplashPage {
        site_name: state.settings.site_name(),
        heading,
        message,
        target_url: url.target_url.clone(),
        destination_host: target::host_of(&url.target_url).unwrap_or_default(),
        delay_seconds,
        countdown: i18n::format(
            lang,
            "link.splash.countdown",
            &[("seconds", delay_seconds.to_string())],
        ),
        lang,
        theme: theme::current(),
    }
    .themed();
    render(page, StatusCode::OK)
}

fn password_page(
    state: &AppState,
    slug: &str,
    error: Option<&str>,
    status: StatusCode,
) -> Response {
    let page = PasswordPage {
        site_name: state.settings.site_name(),
        slug: slug.to_string(),
        error: error.map(str::to_string),
        lang: i18n::current(),
        theme: theme::current(),
    }
    .themed();
    render(page, status)
}

fn not_found_page(state: &AppState) -> Response {
    let lang = i18n::current();
    let page = LinkErrorPage {
        site_name: state.settings.site_name(),
        status_code: 404,
        title: lang.t("link.not_found.title").to_string(),
        message: lang.t("link.not_found.message").to_string(),
        lang,
        theme: theme::current(),
    }
    .themed();
    render(page, StatusCode::NOT_FOUND)
}

/// `title_key` and `message_key` are catalogue keys, not display strings.
fn gone_page(state: &AppState, title_key: &str, message_key: &str) -> Response {
    let lang = i18n::current();
    let page = LinkErrorPage {
        site_name: state.settings.site_name(),
        status_code: 410,
        title: lang.t(title_key).to_string(),
        message: lang.t(message_key).to_string(),
        lang,
        theme: theme::current(),
    }
    .themed();
    render(page, StatusCode::GONE)
}

fn render<T: Template>(template: T, status: StatusCode) -> Response {
    match template.render() {
        Ok(html) => {
            let mut response = (status, Html(html)).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(err) => AppError::internal(format!("template error: {err}")).into_response(),
    }
}
