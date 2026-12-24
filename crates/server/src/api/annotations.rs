//! Highlights, notes and bookmarks in the reader. Access to the library is the permission, as
//! for reading; each person sees only their own.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::reading::{BookFormat, format_of};
use super::{Body, Path, Private, Query, Shared};
use crate::annotations::{self, Annotation, AnnotationChange, NewAnnotation};
use crate::auth::Viewer;
use crate::catalog;
use crate::delivery::disposition;
use crate::error::{ErrorBody, Result};

/// The edition's format, if the viewer may see it and it can be read.
async fn readable(app: &Shared, viewer: &Viewer, id: &str) -> Result<BookFormat> {
    let (kind, file) = catalog::book_file(&app.db.read, viewer, id).await?;
    format_of(kind, &file)
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Markdown,
    Json,
}

#[derive(Deserialize, IntoParams)]
pub struct ExportQuery {
    #[param(inline)]
    format: ExportFormat,
}

/// Your highlights, notes and bookmarks in a book, in its order
#[utoipa::path(get, path = "/editions/{id}/annotations", tag = "annotations", params(("id" = String, Path)),
    responses((status = 200, body = [Annotation]), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn all(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Vec<Annotation>>> {
    readable(&app, &viewer, &id).await?;
    annotations::list(&app.db, &viewer, &id).await.map(Private)
}

/// Highlight a passage, or bookmark a place or page
#[utoipa::path(post, path = "/editions/{id}/annotations", tag = "annotations", params(("id" = String, Path)),
    request_body = NewAnnotation,
    responses((status = 200, body = Annotation), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<NewAnnotation>,
) -> Result<Private<Annotation>> {
    let paged = readable(&app, &viewer, &id).await? != BookFormat::Epub;
    annotations::add(&app.db, &viewer, &id, paged, body).await.map(Private)
}

/// Change the colour or the note
#[utoipa::path(patch, path = "/editions/{id}/annotations/{annotation}", tag = "annotations",
    params(("id" = String, Path), ("annotation" = String, Path)), request_body = AnnotationChange,
    responses((status = 200, body = Annotation), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn change(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, annotation)): Path<(String, String)>,
    Body(body): Body<AnnotationChange>,
) -> Result<Private<Annotation>> {
    readable(&app, &viewer, &id).await?;
    annotations::change(&app.db, &viewer, &id, &annotation, body).await.map(Private)
}

/// Remove a highlight or bookmark, with its note
#[utoipa::path(delete, path = "/editions/{id}/annotations/{annotation}", tag = "annotations",
    params(("id" = String, Path), ("annotation" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, annotation)): Path<(String, String)>,
) -> Result<StatusCode> {
    readable(&app, &viewer, &id).await?;
    annotations::remove(&app.db, &viewer, &id, &annotation).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Your highlights, notes and bookmarks in a book, as a file
#[utoipa::path(get, path = "/editions/{id}/annotations/export", tag = "annotations",
    params(("id" = String, Path), ExportQuery),
    responses((status = 200, content_type = "text/markdown"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn export(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ExportQuery>,
) -> Result<Response> {
    readable(&app, &viewer, &id).await?;
    let list = annotations::list(&app.db, &viewer, &id).await?;
    let title = catalog::edition_files(&app.db.read, &viewer, &id).await?.0;
    let (kind, extension, body) = match query.format {
        ExportFormat::Markdown => {
            ("text/markdown; charset=utf-8", "md", annotations::markdown(&title, &list))
        }
        ExportFormat::Json => {
            let body = serde_json::json!({ "title": title, "annotations": list });
            ("application/json", "json", body.to_string())
        }
    };
    let name = format!("{title} - notes.{extension}");
    let headers = [
        (header::CONTENT_TYPE, kind.to_owned()),
        (header::CONTENT_DISPOSITION, disposition("attachment", &name)),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((headers, body).into_response())
}
