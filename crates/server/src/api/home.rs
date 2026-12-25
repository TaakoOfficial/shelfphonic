use axum::extract::State;
use axum::http::StatusCode;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::catalog::WorkSummary;
use crate::error::{ErrorBody, Result};
use crate::home::{self, Favourites, Layout, NextInSeries, Recommendation};
use crate::podcasts::EpisodeDetail;

/// Which sections your home page shows, and in what order
#[utoipa::path(get, path = "/home/layout", tag = "home", responses((status = 200, body = Layout)))]
pub async fn layout(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Layout>> {
    home::layout(&app.db, &viewer).await.map(Private)
}

/// Arrange your home page. Sections left out are shown, after the ones given.
#[utoipa::path(put, path = "/home/layout", tag = "home", request_body = Layout,
    responses((status = 200, body = Layout), (status = 422, body = ErrorBody)))]
pub async fn save_layout(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<Layout>,
) -> Result<Private<Layout>> {
    home::save_layout(&app.db, &viewer, body).await.map(Private)
}

/// Go back to the usual home page
#[utoipa::path(delete, path = "/home/layout", tag = "home", responses((status = 200, body = Layout)))]
pub async fn reset_layout(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Layout>> {
    home::reset_layout(&app.db, &viewer).await.map(Private)
}

/// The next book of each series you are part way through
#[utoipa::path(get, path = "/home/next-in-series", tag = "home",
    responses((status = 200, body = [NextInSeries])))]
pub async fn next_in_series(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<NextInSeries>>> {
    home::next_in_series(&app.db, &viewer).await.map(Private)
}

/// Books you have not started that share a series, author, narrator or genre with yours
#[utoipa::path(get, path = "/home/recommendations", tag = "home",
    responses((status = 200, body = [Recommendation])))]
pub async fn recommendations(
    State(app): State<Shared>,
    viewer: Viewer,
) -> Result<Private<Vec<Recommendation>>> {
    home::recommendations(&app.db, &viewer).await.map(Private)
}

/// Books you asked not to be recommended, the latest first
#[utoipa::path(get, path = "/home/dismissed", tag = "home",
    responses((status = 200, body = [WorkSummary])))]
pub async fn dismissed(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<WorkSummary>>> {
    home::dismissed(&app.db, &viewer).await.map(Private)
}

/// Stop recommending a book to you
#[utoipa::path(put, path = "/home/dismissed/{work_id}", tag = "home", params(("work_id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn dismiss(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(work_id): Path<String>,
) -> Result<StatusCode> {
    home::dismiss(&app.db, &viewer, &work_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Let a book be recommended again
#[utoipa::path(delete, path = "/home/dismissed/{work_id}", tag = "home", params(("work_id" = String, Path)),
    responses((status = 204)))]
pub async fn restore(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(work_id): Path<String>,
) -> Result<StatusCode> {
    home::restore(&app.db, &viewer, &work_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The authors and narrators of most of the books you have taken up
#[utoipa::path(get, path = "/home/favourites", tag = "home", responses((status = 200, body = Favourites)))]
pub async fn favourites(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Favourites>> {
    home::favourites(&app.db, &viewer).await.map(Private)
}

/// Podcast episodes of the last 30 days that you have not started
#[utoipa::path(get, path = "/home/new-episodes", tag = "home",
    responses((status = 200, body = [EpisodeDetail])))]
pub async fn new_episodes(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<EpisodeDetail>>> {
    home::new_episodes(&app.db, &viewer).await.map(Private)
}
