use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::bookmarks::{self, Bookmark};
use crate::catalog;
use crate::error::{ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BookmarkTitle {
    title: String,
}

/// Your bookmarks in a recording, in order
#[utoipa::path(get, path = "/editions/{id}/bookmarks", tag = "bookmarks", params(("id" = String, Path)),
    responses((status = 200, body = [Bookmark]), (status = 404, body = ErrorBody)))]
pub async fn all(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Vec<Bookmark>>> {
    catalog::edition_length(&app.db.read, &viewer, &id).await?;
    bookmarks::list(&app.db, &viewer, Some(&id)).await.map(Private)
}

/// Mark a second of a recording, or rename the mark already there
#[utoipa::path(put, path = "/editions/{id}/bookmarks/{seconds}", tag = "bookmarks",
    params(("id" = String, Path), ("seconds" = i64, Path)), request_body = BookmarkTitle,
    responses((status = 200, body = Bookmark), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn save(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, seconds)): Path<(String, i64)>,
    Body(body): Body<BookmarkTitle>,
) -> Result<Private<Bookmark>> {
    let saved = bookmarks::save(&app.db, &viewer, &id, seconds, &body.title).await?;
    app.bookmarks_changed(&viewer);
    Ok(Private(saved))
}

/// Remove a bookmark
#[utoipa::path(delete, path = "/editions/{id}/bookmarks/{seconds}", tag = "bookmarks",
    params(("id" = String, Path), ("seconds" = i64, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, seconds)): Path<(String, i64)>,
) -> Result<StatusCode> {
    bookmarks::remove(&app.db, &viewer, &id, seconds).await?;
    app.bookmarks_changed(&viewer);
    Ok(StatusCode::NO_CONTENT)
}
