//! The native HTTP API. Handlers parse, authorize and delegate; rules live elsewhere.

mod account;
mod annotations;
mod api_keys;
mod app_passwords;
mod audiobooks;
mod backups;
mod bookmarks;
mod content;
mod dashboard;
mod email;
mod ereaders;
mod files;
mod fonts;
mod goals;
mod home;
mod imports;
mod instance;
mod libraries;
mod listening;
mod lists;
mod management;
mod matching;
mod metadata;
mod narration;
mod oidc;
mod passkeys;
mod plugin_folders;
mod plugins;
mod podcasts;
mod progress;
mod ratings;
mod reading;
mod requests;
mod session;
mod smart;
mod statistics;
mod streams;
mod system;
mod two_factor;
mod users;
mod webdav;
mod webhooks;
mod works;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Request};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tower_http::trace::{DefaultOnFailure, TraceLayer};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::error::AppError;

pub(crate) use reading::BookFormat;

type Shared = Arc<App>;

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(AppError))]
struct Body<T>(T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(AppError))]
struct Query<T>(T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(AppError))]
struct Path<T>(T);

#[derive(OpenApi)]
#[openapi(
    info(title = "Shelfphonic API", description = "Native API of the Shelfphonic media server."),
    modifiers(&Security),
    security(("bearer" = [])),
)]
struct Document;

struct Security;

impl Modify for Security {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        let bearer = HttpBuilder::new()
            .scheme(HttpAuthScheme::Bearer)
            .bearer_format("JWT")
            .description(Some(
                "An access token from signing in, or an API key. Keys reach the library, not accounts, \
                 signing in, imports, webhooks or plugins.",
            ))
            .build();
        api.components.get_or_insert_default().add_security_scheme("bearer", SecurityScheme::Http(bearer));
    }
}

/// One function for each area: every route added leaves a large value on the stack until its
/// function returns, and Windows gives the main thread little of it.
fn routes() -> OpenApiRouter<Shared> {
    let mut api = OpenApiRouter::with_openapi(Document::openapi());
    for area in [accounts, hosted, libraries, catalog, audio, personal, podcasts, discovery, extensions] {
        api = area(api);
    }
    api
}

fn accounts(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(session::setup_status, session::setup))
        .routes(routes!(session::login))
        .routes(routes!(session::refresh))
        .routes(routes!(session::logout))
        .routes(routes!(session::prove))
        .routes(routes!(session::me))
        .routes(routes!(session::change_password))
        .routes(routes!(session::list_sessions))
        .routes(routes!(session::revoke_session))
        .routes(routes!(app_passwords::list, app_passwords::create))
        .routes(routes!(app_passwords::revoke))
        .routes(routes!(api_keys::list_keys, api_keys::create_key))
        .routes(routes!(api_keys::revoke_key))
        .routes(routes!(webhooks::list, webhooks::create))
        .routes(routes!(webhooks::update, webhooks::remove))
        .routes(routes!(webhooks::renew_secret))
        .routes(routes!(webhooks::test))
        .routes(routes!(two_factor::status))
        .routes(routes!(two_factor::setup))
        .routes(routes!(two_factor::confirm))
        .routes(routes!(two_factor::recovery_codes))
        .routes(routes!(two_factor::disable))
        .routes(routes!(two_factor::reset))
        .routes(routes!(passkeys::start))
        .routes(routes!(passkeys::add))
        .routes(routes!(passkeys::rename, passkeys::remove))
        .routes(routes!(passkeys::sign_in_start))
        .routes(routes!(passkeys::sign_in_finish))
        .routes(routes!(passkeys::reset_passkeys))
        .routes(routes!(oidc::methods))
        .routes(routes!(oidc::own))
        .routes(routes!(oidc::settings, oidc::save, oidc::remove))
        .routes(routes!(oidc::start))
        .routes(routes!(oidc::callback))
        .routes(routes!(oidc::code))
        .routes(routes!(oidc::link))
        .routes(routes!(oidc::unlink))
        .routes(routes!(oidc::reset_provider_link))
        .routes(routes!(users::list, users::create))
        .routes(routes!(users::update, users::delete))
        .routes(routes!(account::email, account::set_email))
        .routes(routes!(account::confirm_email))
        .routes(routes!(account::remove_email))
        .routes(routes!(account::set_notifications))
        .routes(routes!(account::set_email_language))
        .routes(routes!(account::clear_own_bounce))
        .routes(routes!(account::recover))
        .routes(routes!(account::reset_password))
        .routes(routes!(email::settings, email::save, email::remove))
        .routes(routes!(email::test))
        .routes(routes!(email::bounce_page))
        .routes(routes!(email::clear_bounce))
        .routes(routes!(email::save_mailbox, email::remove_mailbox))
        .routes(routes!(email::check_mailbox))
        .routes(routes!(backups::get_destination, backups::save_destination, backups::remove_destination))
        .routes(routes!(backups::test_destination))
        .routes(routes!(ereaders::list, ereaders::add))
        .routes(routes!(ereaders::history))
        .routes(routes!(ereaders::remove))
        .routes(routes!(ereaders::send))
}

fn hosted(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(instance::get)).routes(routes!(instance::logo)).routes(routes!(instance::limits))
}

fn libraries(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(libraries::list, libraries::create))
        .routes(routes!(libraries::update, libraries::delete))
        .routes(routes!(libraries::add_location))
        .routes(routes!(libraries::remove_location))
        .routes(routes!(libraries::add_bucket))
        .routes(routes!(libraries::set_keys))
        .routes(routes!(webdav::add_webdav))
        .routes(routes!(webdav::set_login))
        .routes(routes!(plugin_folders::add_plugin_folder))
        .routes(routes!(libraries::scan))
        .routes(routes!(libraries::purge_missing))
        .routes(routes!(system::list_jobs))
        .routes(routes!(system::get_job))
        .routes(routes!(system::cancel_job))
        .routes(routes!(system::pause_job))
        .routes(routes!(system::resume_job))
        .routes(routes!(system::info))
        .routes(routes!(dashboard::get))
        .routes(routes!(dashboard::rotate_node_keys))
}

fn catalog(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(works::list))
        .routes(routes!(works::get, works::update))
        .routes(routes!(works::merge))
        .routes(routes!(works::update_edition))
        .routes(routes!(works::split_edition))
        .routes(routes!(works::authors))
        .routes(routes!(works::narrators))
        .routes(routes!(works::series))
        .routes(routes!(works::genres))
        .routes(routes!(files::cover, metadata::use_cover))
        .routes(routes!(metadata::settings, metadata::save_settings))
        .routes(routes!(metadata::matches))
        .routes(routes!(metadata::match_detail))
        .routes(routes!(metadata::preview))
        .routes(routes!(ratings::list))
        .routes(routes!(ratings::accept))
        .routes(routes!(ratings::dismiss))
        .routes(routes!(matching::status, matching::start, matching::discard))
        .routes(routes!(matching::items))
        .routes(routes!(matching::accept))
        .routes(routes!(matching::skip))
        .routes(routes!(matching::accept_many))
        .routes(routes!(matching::cancel))
        .routes(routes!(files::content))
        .routes(routes!(files::archive))
        .routes(routes!(files::stream))
        .routes(routes!(files::converted))
        .routes(routes!(files::converted_hls))
        .routes(routes!(podcasts::converted))
        .routes(routes!(podcasts::converted_hls))
        .routes(routes!(imports::upload))
        .routes(routes!(imports::preview))
        .routes(routes!(imports::apply))
        .routes(routes!(imports::discard))
}

fn audio(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(audiobooks::get))
        .routes(routes!(audiobooks::chapters))
        .routes(routes!(audiobooks::track_order))
        .routes(routes!(audiobooks::start))
        .routes(routes!(audiobooks::job))
        .routes(routes!(audiobooks::cancel))
        .routes(routes!(audiobooks::output))
        .routes(routes!(audiobooks::delete_output))
        .routes(routes!(audiobooks::made_files, audiobooks::delete_made))
}

fn personal(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(lists::all, lists::create))
        .routes(routes!(lists::get, lists::update, lists::delete))
        .routes(routes!(lists::add))
        .routes(routes!(lists::remove))
        .routes(routes!(progress::get, progress::report, progress::forget))
        .routes(routes!(reading::get, reading::report, reading::forget))
        .routes(routes!(reading::open))
        .routes(routes!(reading::time))
        .routes(routes!(reading::file))
        .routes(routes!(reading::resource))
        .routes(routes!(reading::page))
        .routes(routes!(narration::narration))
        .routes(routes!(narration::audio))
        .routes(routes!(annotations::all, annotations::add))
        .routes(routes!(annotations::everything))
        .routes(routes!(annotations::export))
        .routes(routes!(annotations::change, annotations::remove))
        .routes(routes!(listening::history))
        .routes(routes!(listening::report))
        .routes(routes!(streams::playing, streams::stopped))
        .routes(routes!(bookmarks::all))
        .routes(routes!(bookmarks::save, bookmarks::remove))
        .routes(routes!(fonts::list, fonts::add))
        .routes(routes!(fonts::file))
        .routes(routes!(fonts::remove))
        .routes(routes!(goals::get, goals::set))
}

fn podcasts(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(podcasts::list, podcasts::add))
        .routes(routes!(podcasts::export, podcasts::import))
        .routes(routes!(podcasts::started))
        .routes(routes!(podcasts::get, podcasts::update, podcasts::remove))
        .routes(routes!(podcasts::refresh))
        .routes(routes!(podcasts::cover))
        .routes(routes!(podcasts::episode))
        .routes(routes!(podcasts::stream))
        .routes(routes!(podcasts::download, podcasts::discard))
        .routes(routes!(podcasts::progress, podcasts::report, podcasts::forget))
        .routes(routes!(podcasts::heard))
}

fn discovery(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(statistics::get))
        .routes(routes!(home::layout, home::save_layout, home::reset_layout))
        .routes(routes!(home::next_in_series))
        .routes(routes!(home::recommendations))
        .routes(routes!(home::dismissed))
        .routes(routes!(home::dismiss, home::restore))
        .routes(routes!(home::favourites))
        .routes(routes!(home::new_episodes))
        .routes(routes!(smart::all, smart::create))
        .routes(routes!(smart::get, smart::update, smart::delete))
        .routes(routes!(smart::works))
        .routes(routes!(smart::preview))
        .routes(routes!(smart::languages))
        .routes(routes!(content::providers))
        .routes(routes!(content::set_provider))
        .routes(routes!(content::search))
        .routes(routes!(content::destinations))
        .routes(routes!(content::set_destination))
        .routes(routes!(content::downloads, content::add))
        .routes(routes!(content::dismiss))
        .routes(routes!(requests::list, requests::create))
        .routes(routes!(requests::waiting))
        .routes(routes!(requests::unread))
        .routes(routes!(requests::seen))
        .routes(routes!(requests::remove))
        .routes(routes!(requests::decline))
        .routes(routes!(requests::fulfil))
        .routes(routes!(requests::books))
}

fn extensions(api: OpenApiRouter<Shared>) -> OpenApiRouter<Shared> {
    api.routes(routes!(plugins::list, plugins::add))
        .routes(routes!(plugins::update, plugins::remove))
        .routes(routes!(plugins::approve))
        .routes(routes!(plugins::settings))
        .routes(routes!(plugins::refresh))
        .routes(routes!(plugins::renew_secret))
        .routes(routes!(plugins::test))
        .routes(routes!(plugins::run))
        .routes(routes!(plugins::export))
        .routes(routes!(plugins::import))
        .routes(routes!(plugins::metadata_sources))
        .routes(routes!(plugins::plugin_matches))
        .routes(routes!(plugins::plugin_cover))
        .routes(routes!(plugins::use_plugin_cover))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    let mut api = OpenApiRouter::with_openapi(Document::openapi()).nest("/api/v1", routes()).into_openapi();
    // Handlers in different modules share names; ids must be unique across the document.
    for item in api.paths.paths.values_mut() {
        for operation in [&mut item.get, &mut item.post, &mut item.put, &mut item.patch, &mut item.delete]
            .into_iter()
            .flatten()
        {
            let tag = operation.tags.as_ref().and_then(|t| t.first()).map_or("api", String::as_str);
            let name = operation.operation_id.as_deref().unwrap_or_default();
            operation.operation_id = Some(format!("{tag}_{name}"));
        }
    }
    api
}

pub fn router(app: Shared) -> Router {
    let (api, _) = routes().split_for_parts();
    let document = openapi();
    let api = api
        .route("/openapi.json", get(|| async move { Json(document) }))
        .fallback(|| async { AppError::not_found("unknown_endpoint", "There is no such endpoint.") })
        .method_not_allowed_fallback(|| async { StatusCode::METHOD_NOT_ALLOWED });
    let apps = if app.config.app_api { crate::abs::routes() } else { Router::new() };
    Router::new()
        .merge(apps)
        .merge(crate::opds::routes())
        .merge(crate::koreader::routes())
        .nest("/api/v1", api)
        .nest("/management/v1", management::routes())
        .nest("/node/v1", crate::nodes::routes())
        .route("/health/live", get(|| async { "ok" }))
        .route("/health/ready", get(system::ready))
        .route("/metrics", get(crate::metrics::scrape))
        .layer(from_fn_with_state(app.clone(), crate::instance::gate::gate))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(
            TraceLayer::new_for_http()
                // The path only: a query string may hold what someone searched for.
                .make_span_with(|request: &Request| {
                    tracing::info_span!("request", method = %request.method(), path = crate::abs::loggable(request.uri().path()))
                })
                .on_response(|response: &Response, latency: Duration, _: &tracing::Span| {
                    tracing::debug!(status = response.status().as_u16(), ms = latency.as_millis(), "done");
                })
                .on_failure(DefaultOnFailure::new()),
        )
        .with_state(app)
}

/// JSON that must not be stored by a browser or proxy.
struct Private<T>(T);

impl<T: Serialize> IntoResponse for Private<T> {
    fn into_response(self) -> Response {
        ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(self.0)).into_response()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    #[test]
    fn operation_ids_are_unique() {
        let api = super::openapi();
        let ids: Vec<_> = api
            .paths
            .paths
            .values()
            .flat_map(|p| [&p.get, &p.post, &p.put, &p.patch, &p.delete].into_iter().flatten())
            .map(|o| o.operation_id.clone())
            .collect();
        assert!(ids.len() > 30);
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    /// Every part of the API is either open to keys or listed here as closed to them.
    #[test]
    fn keys_reach_nothing_about_accounts() {
        let closed: HashSet<String> = super::openapi()
            .paths
            .paths
            .keys()
            .filter(|path| !crate::auth::api_keys::reaches(path))
            .map(|path| path.split('/').nth(3).unwrap_or_default().to_owned())
            .collect();
        let expected = [
            "auth",
            "backup-destination",
            "dashboard",
            "email",
            "ereaders",
            "fonts",
            "imports",
            "instance",
            "made-files",
            "oidc",
            "plugins",
            "rating-suggestions",
            "reading-time",
            "setup",
            "users",
            "webhooks",
        ];
        assert_eq!(closed, expected.map(String::from).into());
        assert!(crate::auth::api_keys::reaches("/api/v1/auth/me"));
        assert!(!crate::auth::api_keys::reaches("/api/v1/auth/api-keys"));
        assert!(!crate::auth::api_keys::reaches("/api/libraries"));
    }
}
