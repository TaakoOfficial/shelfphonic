use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::bookmarks::{self, Bookmark, Late};
use crate::catalog;
use crate::error::{ErrorBody, Result};
use crate::moves::{self, Since};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BookmarkTitle {
    title: String,
    /// With `age_ms`: the name that was changed, or nothing for a new bookmark.
    base: Option<String>,
    /// How long ago this was done, for a change sent late. Then a removal made since stands,
    /// and a name given on another device is kept beside this one.
    age_ms: Option<i64>,
    /// The `layout` of the edition the second was measured in, if the player has it.
    layout: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
pub struct RemoveQuery {
    /// The name last seen. If it has changed since, nothing is removed.
    seen: Option<String>,
    /// How long ago it was removed, for a change sent late.
    #[serde(default)]
    age_ms: i64,
    /// The `layout` of the edition the second was measured in, if the player has it.
    layout: Option<i64>,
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
    responses((status = 200, body = Bookmark), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn save(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, seconds)): Path<(String, i64)>,
    Body(body): Body<BookmarkTitle>,
) -> Result<Private<Bookmark>> {
    let seconds = match body.layout {
        Some(layout) => {
            catalog::edition_length(&app.db.read, &viewer, &id).await?;
            moves::current_second(&app.db.read, &id, Since::Layout(layout), seconds).await?
        }
        None => seconds,
    };
    let late = body.age_ms.map(|age_ms| Late { base: body.base.as_deref(), age_ms });
    let saved = bookmarks::save(&app.db, &viewer, &id, seconds, &body.title, late).await?;
    app.bookmarks_changed(&viewer);
    Ok(Private(saved))
}

/// Remove a bookmark
#[utoipa::path(delete, path = "/editions/{id}/bookmarks/{seconds}", tag = "bookmarks",
    params(("id" = String, Path), ("seconds" = i64, Path), RemoveQuery),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, seconds)): Path<(String, i64)>,
    Query(query): Query<RemoveQuery>,
) -> Result<StatusCode> {
    let seconds = match query.layout {
        Some(layout) => {
            catalog::edition_length(&app.db.read, &viewer, &id).await?;
            moves::current_second(&app.db.read, &id, Since::Layout(layout), seconds).await?
        }
        None => seconds,
    };
    bookmarks::remove(&app.db, &viewer, &id, seconds, query.seen.as_deref(), query.age_ms).await?;
    app.bookmarks_changed(&viewer);
    Ok(StatusCode::NO_CONTENT)
}
