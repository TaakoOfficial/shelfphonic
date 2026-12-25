//! The API that Audiobookshelf apps speak, translated to this server's own modules.
//! Nothing here holds rules or queries. See docs/abs-compatibility for the contract.
//!
//! In that API a "library item" is one book. Here it is one audiobook edition, and the
//! edition's id is the item's id; see `catalog::items`.

mod account;
mod browse;
pub(crate) mod hls;
mod lists;
mod me;
mod places;
mod play;
mod podcast_shape;
mod podcasts;
mod shape;
mod smart;
mod socket;

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::extract::{FromRequestParts, Query};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post};
use serde_json::{Value, json};

use crate::App;
use crate::auth::Viewer;
use crate::error::AppError;

type Shared = Arc<App>;

/// The Audiobookshelf release whose API this follows. Apps choose their requests by it:
/// from 2.26 they use expiring tokens.
pub const API_VERSION: &str = "2.26.0";

/// An error as these apps expect it: a status and a sentence. They show the sentence.
struct Plain(AppError);

type Reply<T = axum::Json<Value>> = Result<T, Plain>;

impl<E: Into<AppError>> From<E> for Plain {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Plain {
    fn into_response(self) -> Response {
        let status = match self.0.status() {
            StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
            status => status,
        };
        (status, self.0.to_string()).into_response()
    }
}

/// What these apps expect from a change that returns nothing.
const DONE: &str = "OK";

/// A caller fetching media. Players and downloaders can't always send a header, so these
/// routes, and only these, also take the access token from the address.
struct MediaViewer(Viewer);

impl FromRequestParts<Shared> for MediaViewer {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, AppError> {
        #[derive(serde::Deserialize)]
        struct Token {
            token: Option<String>,
        }
        if parts.headers.contains_key(header::AUTHORIZATION) {
            return Viewer::from_request_parts(parts, app).await.map(Self);
        }
        let token = Query::<Token>::try_from_uri(&parts.uri).ok().and_then(|q| q.0.token);
        app.auth.authenticate(&token.ok_or_else(AppError::unauthorized)?).await.map(Self)
    }
}

/// The path as it may be logged. A playback session's id opens its audio, so it is secret.
pub fn loggable(path: &str) -> &str {
    if path.starts_with("/public/session/") {
        "/public/session/..."
    } else if path.starts_with("/api/session/") && !path.starts_with("/api/session/local") {
        "/api/session/..."
    } else {
        path
    }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/ping", get(async || axum::Json(json!({ "success": true }))))
        .route("/healthcheck", get(async || DONE))
        .route("/status", get(account::status))
        // The web client has a page at the same address.
        .route(
            "/login",
            post(account::login).get(|State(app): State<Shared>, uri: axum::http::Uri| {
                crate::web::client(uri, app.nodes.origins().into())
            }),
        )
        .route("/logout", post(account::logout))
        .route("/auth/refresh", post(account::refresh))
        .route("/api/authorize", post(account::authorize))
        .route("/api/libraries", get(browse::libraries))
        .route("/api/libraries/{id}", get(browse::library))
        .route("/api/libraries/{id}/filterdata", get(browse::filterdata))
        .route("/api/libraries/{id}/items", get(browse::items))
        .route("/api/libraries/{id}/series", get(browse::series_list))
        .route("/api/libraries/{id}/authors", get(browse::authors))
        .route("/api/libraries/{id}/narrators", get(browse::narrators))
        .route("/api/libraries/{id}/personalized", get(browse::personalized))
        .route("/api/libraries/{id}/search", get(browse::search))
        .route("/api/libraries/{id}/stats", get(browse::stats))
        .route("/api/libraries/{id}/playlists", get(lists::library_playlists))
        .route("/api/libraries/{id}/collections", get(lists::library_collections))
        .route("/api/collections", get(lists::collections).post(lists::create_collection))
        .route(
            "/api/collections/{id}",
            get(lists::collection).patch(lists::update_collection).delete(lists::delete_collection),
        )
        .route("/api/collections/{id}/book", post(lists::add_book))
        .route("/api/collections/{id}/book/{book}", delete(lists::remove_book))
        .route("/api/collections/{id}/batch/add", post(lists::add_books))
        .route("/api/collections/{id}/batch/remove", post(lists::remove_books))
        .route("/api/playlists", get(lists::playlists).post(lists::create_playlist))
        .route("/api/playlists/collection/{id}", post(lists::from_collection))
        .route(
            "/api/playlists/{id}",
            get(lists::playlist).patch(lists::update_playlist).delete(lists::delete_playlist),
        )
        .route("/api/playlists/{id}/item", post(lists::add_item))
        .route("/api/playlists/{id}/item/{item}", delete(lists::remove_item))
        .route("/api/playlists/{id}/batch/add", post(lists::add_items))
        .route("/api/playlists/{id}/batch/remove", post(lists::remove_items))
        .route("/api/series/{id}", get(browse::series))
        .route("/api/authors/{id}", get(browse::author))
        .route("/api/items/batch/get", post(browse::batch))
        .route("/api/items/{id}", get(browse::item))
        .route("/api/items/{id}/cover", get(play::cover))
        .route("/api/items/{id}/play", post(play::start))
        .route("/api/items/{id}/file/{file}", get(play::file))
        .route("/api/items/{id}/file/{file}/download", get(play::download))
        .route("/api/items/{id}/ebook", get(play::ebook))
        .route("/api/items/{id}/ebook/{file}", get(play::ebook_file))
        .route("/api/session/local", post(play::import))
        .route("/api/session/local-all", post(play::import_all))
        .route("/api/session/{id}", get(play::session))
        .route("/api/session/{id}/sync", post(play::sync))
        .route("/api/session/{id}/close", post(play::close))
        .route("/public/session/{id}/track/{index}", get(play::track))
        .route("/public/session/{id}/hls/{name}", get(hls::file))
        .route("/api/me", get(me::me))
        .route("/api/me/items-in-progress", get(me::items_in_progress))
        .route("/api/me/listening-stats", get(me::listening_stats))
        .route("/api/me/listening-sessions", get(me::listening_sessions))
        .route("/api/me/progress/batch/update", patch(me::update_batch))
        .route(
            "/api/me/progress/{id}",
            get(me::progress).patch(me::update_progress).delete(me::forget_progress),
        )
        .route(
            "/api/me/progress/{id}/{episode}",
            get(podcasts::progress).patch(me::update_episode_progress).delete(podcasts::forget),
        )
        .route("/api/me/bookmarks/{id}", get(me::bookmarks))
        .route("/api/me/item/{id}/bookmark", post(me::save_bookmark).patch(me::save_bookmark))
        .route("/api/me/item/{id}/bookmark/{time}", delete(me::remove_bookmark))
        .route("/socket.io/", get(socket::connect))
        .route("/api/{*rest}", any(unsupported))
        .merge(podcasts::routes())
}

async fn unsupported(method: Method, uri: axum::http::Uri) -> StatusCode {
    tracing::info!(%method, path = loggable(uri.path()), "an app asked for something not supported yet");
    StatusCode::NOT_FOUND
}

#[cfg(test)]
mod tests {
    use super::loggable;

    #[test]
    fn playback_secrets_stay_out_of_the_log() {
        assert!(!loggable("/public/session/abc/track/1").contains("abc"));
        assert!(!loggable("/api/session/abc/sync").contains("abc"));
        assert_eq!(loggable("/api/session/local-all"), "/api/session/local-all");
        assert_eq!(loggable("/api/items/abc"), "/api/items/abc");
    }
}
