use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use utoipa::IntoParams;

use super::{Body, Path, Private, Query, Shared};
use crate::audiobook::jobs::{AudioJob, AudioJobRequest};
use crate::audiobook::made::{self, MadeFiles};
use crate::audiobook::{self, AudiobookView, ChaptersInput, TrackOrder};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::catalog::FileLocation;
use crate::delivery::serve;
use crate::error::{AppError, ErrorBody, Result};

async fn record(app: &Shared, viewer: &Viewer, client: &ClientInfo, action: &str, target: &str) {
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, action, Some(target), Some(client)).await;
}

/// An audiobook's files, chapters, what looks wrong and its jobs. For people who may edit.
#[utoipa::path(get, path = "/editions/{id}/audio", tag = "audiobooks", params(("id" = String, Path)),
    responses((status = 200, body = AudiobookView), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<AudiobookView>> {
    audiobook::view(&app, &viewer, &id).await.map(Private)
}

/// Replace the chapters. Scans then leave them alone. No file is changed.
#[utoipa::path(put, path = "/editions/{id}/chapters", tag = "audiobooks", params(("id" = String, Path)),
    request_body = ChaptersInput,
    responses((status = 200, body = AudiobookView), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn chapters(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<ChaptersInput>,
) -> Result<Private<AudiobookView>> {
    audiobook::save_chapters(&app, &viewer, &id, body).await?;
    record(&app, &viewer, &client, "audiobook.chapters", &id).await;
    audiobook::view(&app, &viewer, &id).await.map(Private)
}

/// Set the order of the tracks. Scans then keep it. No file is changed.
///
/// Chapters move with their files. Saved places are times in the book, and stay as they are.
#[utoipa::path(put, path = "/editions/{id}/track-order", tag = "audiobooks", params(("id" = String, Path)),
    request_body = TrackOrder,
    responses((status = 200, body = AudiobookView), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn track_order(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<TrackOrder>,
) -> Result<Private<AudiobookView>> {
    audiobook::save_order(&app, &viewer, &id, body).await?;
    record(&app, &viewer, &client, "audiobook.track_order", &id).await;
    audiobook::view(&app, &viewer, &id).await.map(Private)
}

/// Start work on an audiobook's files. New files go to the output folder; originals are only
/// read.
#[utoipa::path(post, path = "/editions/{id}/audio-jobs", tag = "audiobooks", params(("id" = String, Path)),
    request_body = AudioJobRequest,
    responses((status = 200, body = AudioJob), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<AudioJobRequest>,
) -> Result<Private<AudioJob>> {
    let job = app.jobs.audio.enqueue(&app, &viewer, &id, body).await?;
    record(&app, &viewer, &client, "audiobook.job", &id).await;
    Ok(Private(job))
}

/// One job
#[utoipa::path(get, path = "/audio-jobs/{id}", tag = "audiobooks", params(("id" = String, Path)),
    responses((status = 200, body = AudioJob), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn job(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<AudioJob>> {
    app.jobs.audio.get(&viewer, &id).await.map(Private)
}

/// Stop a job. What it had not finished is removed.
#[utoipa::path(post, path = "/audio-jobs/{id}/cancel", tag = "audiobooks", params(("id" = String, Path)),
    responses((status = 200, body = AudioJob), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn cancel(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<AudioJob>> {
    app.jobs.audio.cancel(&viewer, &id).await.map(Private)
}

/// Delete the files a job made. Only those the server made are removed.
#[utoipa::path(delete, path = "/audio-jobs/{id}/files", tag = "audiobooks", params(("id" = String, Path)),
    responses((status = 200, body = AudioJob), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn delete_output(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<AudioJob>> {
    let job = app.jobs.audio.delete_files(&app, &viewer, &id).await?;
    record(&app, &viewer, &client, "audiobook.files_deleted", &job.edition_id).await;
    Ok(Private(job))
}

/// Every folder of made files still on the server, and the limit on them. Administrators only.
#[utoipa::path(get, path = "/made-files", tag = "audiobooks",
    responses((status = 200, body = MadeFiles), (status = 403, body = ErrorBody)))]
pub async fn made_files(State(app): State<Shared>, viewer: Viewer) -> Result<Private<MadeFiles>> {
    made::list(&app, &viewer).await.map(Private)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MadeFolderQuery {
    /// As the list names it.
    folder: String,
}

/// Delete one folder of made files. Administrators only.
#[utoipa::path(delete, path = "/made-files", tag = "audiobooks", params(MadeFolderQuery),
    responses((status = 200, body = MadeFiles), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn delete_made(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Query(query): Query<MadeFolderQuery>,
) -> Result<Private<MadeFiles>> {
    made::delete_folder(&app, &viewer, &query.folder).await?;
    record(&app, &viewer, &client, "audiobook.files_deleted", &query.folder).await;
    made::list(&app, &viewer).await.map(Private)
}

/// Download a file a job made. Supports byte ranges.
#[utoipa::path(get, path = "/audio-jobs/{id}/files/{index}", tag = "audiobooks",
    params(("id" = String, Path), ("index" = usize, Path)),
    responses((status = 200, content_type = "audio/*"), (status = 206, content_type = "audio/*"),
              (status = 403, body = ErrorBody), (status = 404, body = ErrorBody), (status = 416)))]
pub async fn output(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, index)): Path<(String, usize)>,
    request: HeaderMap,
) -> Result<Response> {
    let job = app.jobs.audio.get(&viewer, &id).await?;
    if !viewer.can_download() {
        return Err(AppError::forbidden());
    }
    let file = job
        .files
        .into_iter()
        .nth(index)
        .ok_or_else(|| AppError::not_found("file_not_found", "That file does not exist."))?;
    let format = file.name.rsplit_once('.').map_or("", |(_, ext)| ext).to_owned();
    // Read like any library file, which keeps it inside the folder.
    let location = FileLocation {
        location_id: String::new(),
        provider: "local".to_owned(),
        root: app.config.output_root().display().to_string(),
        path: file.path,
        format,
    };
    serve(&app, location, "attachment", &request).await
}
