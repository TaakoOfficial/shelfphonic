use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::{IntoParams, ToSchema};

use super::podcasts::HistoryEpisode;
use super::{Body, Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::catalog::{self, WorkSummary};
use crate::db::now_ms;
use crate::error::{ErrorBody, Result};
use crate::listening::{self, Offline};
use crate::podcasts;

const PAGE: i64 = 50;

/// What the web player calls itself in the history.
pub(super) const PLAYER: &str = "Shelfphonic web";
/// How the mobile app's `User-Agent` begins; what follows names the phone's system.
const MOBILE: &str = "Shelfphonic mobile (";

/// What reports its own listening here, the web app or ours for phones, as history shows it.
pub(super) fn reporter(headers: &HeaderMap) -> Value {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let (client, name) = match agent.strip_prefix(MOBILE) {
        Some(rest) if rest.starts_with("ios)") => ("Shelfphonic mobile", "iOS"),
        Some(rest) if rest.starts_with("android)") => ("Shelfphonic mobile", "Android"),
        _ => (PLAYER, agent),
    };
    listening::device(&json!({ "clientName": client, "deviceName": name }))
}

#[derive(Serialize, ToSchema)]
pub struct Day {
    /// `YYYY-MM-DD`, where the listener was.
    day: String,
    listened_ms: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Stretch {
    id: String,
    day: String,
    listened_ms: i64,
    /// When it was last heard.
    updated_at: i64,
    /// The program that played it.
    client: String,
    /// The device, as that program described it.
    device: String,
    /// The book, unless this was a podcast.
    work: Option<WorkSummary>,
    /// The episode, if this was a podcast.
    episode: Option<HistoryEpisode>,
}

#[derive(Serialize, ToSchema)]
pub struct History {
    /// Every day with listening, oldest first.
    days: Vec<Day>,
    /// Newest first, 50 to a page.
    sessions: Vec<Stretch>,
    /// Whether there is an older page.
    more: bool,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    /// From 0.
    page: Option<i64>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ListeningReport {
    edition_id: String,
    /// The listener's calendar day, `YYYY-MM-DD`.
    day: String,
    /// Where in the recording it began and where it has got to.
    start_ms: i64,
    position_ms: i64,
    /// Time spent listening in the whole stretch so far.
    listened_ms: i64,
    /// How long ago it began and was last heard. Ages need no agreement on the time.
    began_age_ms: i64,
    age_ms: i64,
    /// The `layout` of the edition the positions were measured in.
    layout: Option<i64>,
}

/// What you have listened to, here and in apps
#[utoipa::path(get, path = "/listening", tag = "listening", params(HistoryQuery),
    responses((status = 200, body = History)))]
pub async fn history(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<HistoryQuery>,
) -> Result<Private<History>> {
    let offset = query.page.unwrap_or(0).max(0).saturating_mul(PAGE);
    let days = podcasts::days(&app.db, &viewer).await?;
    let (sessions, total) = podcasts::history(&app.db, &viewer, PAGE, offset).await?;
    let editions: Vec<String> = sessions.iter().filter_map(|s| s.edition_id.clone()).collect();
    let works: std::collections::HashMap<String, WorkSummary> =
        catalog::works_of_editions(&app.db.read, &viewer, &editions).await?.into_iter().collect();
    let heard: Vec<&str> = sessions.iter().filter_map(|s| s.episode_id.as_deref()).collect();
    let episodes = super::podcasts::history_episodes(&app.db, &heard).await?;
    let more = total > offset.saturating_add(PAGE);
    Ok(Private(History {
        days: days.into_iter().map(|(day, listened_ms)| Day { day, listened_ms }).collect(),
        sessions: sessions
            .into_iter()
            .filter_map(|s| {
                let text = |key: &str| s.device[key].as_str().unwrap_or_default().to_owned();
                let work = s.edition_id.as_ref().and_then(|id| works.get(id)).cloned();
                let episode = s.episode_id.as_ref().and_then(|id| episodes.iter().find(|e| e.id == *id));
                // A book the person may no longer see is left out.
                (work.is_some() || episode.is_some()).then(|| Stretch {
                    client: text("clientName"),
                    device: text("deviceName"),
                    work,
                    episode: episode.cloned(),
                    id: s.id,
                    day: s.day,
                    listened_ms: s.listened_ms,
                    updated_at: s.updated_at,
                })
            })
            .collect(),
        more,
    }))
}

/// Report a stretch of listening. Send it again as it goes on; the id keeps it one entry.
///
/// The position is not saved by this: see the progress routes.
#[utoipa::path(put, path = "/listening/{id}", tag = "listening", params(("id" = String, Path)),
    request_body = ListeningReport,
    responses((status = 204), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn report(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    headers: HeaderMap,
    Body(body): Body<ListeningReport>,
) -> Result<StatusCode> {
    let device = reporter(&headers);
    let now = now_ms();
    let ago = |age: i64| now.saturating_sub(age.max(0));
    let offline = Offline {
        id: &id,
        edition_id: &body.edition_id,
        device: &device,
        player: "web",
        day: Some(&body.day),
        start_ms: body.start_ms,
        position_ms: body.position_ms,
        listened_ms: body.listened_ms,
        started_at: ago(body.began_age_ms),
        updated_at: ago(body.age_ms),
        layout: body.layout,
    };
    listening::keep(&app.db, &viewer, &offline).await?;
    Ok(StatusCode::NO_CONTENT)
}
