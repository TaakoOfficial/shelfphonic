//! Asking for books, and answering.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::catalog::EditionKind;
use crate::email::notify;
use crate::error::{ErrorBody, Result};
use crate::requests::{self, BookRequest, NewRequest, RequestCandidate, RequestPage};
use crate::webhooks::Event;

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct RequestsQuery {
    /// Those waiting for an answer when true, the default; otherwise those answered.
    open: Option<bool>,
    /// From 0.
    page: Option<u32>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    #[schema(max_length = 200)]
    title: String,
    #[schema(max_length = 200)]
    author: String,
    kind: EditionKind,
    #[schema(max_length = 1000)]
    note: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclineRequest {
    #[schema(max_length = 500)]
    reason: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FulfilRequest {
    /// The book in the library that answers it.
    work_id: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct CandidateQuery {
    q: String,
}

#[derive(Serialize, ToSchema)]
pub struct WaitingRequests {
    open: i64,
}

#[derive(Serialize, ToSchema)]
pub struct UnreadAnswers {
    unread: i64,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SeenRequests {
    #[schema(max_items = 50)]
    ids: Vec<String>,
}

async fn record(app: &Shared, admin: &Viewer, action: &str, target: &str, client: &ClientInfo) {
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, action, Some(target), Some(client)).await;
}

/// Says nothing about who asked, or what either side wrote beyond the book's name.
async fn announce(app: &Shared, event: Event, request: &BookRequest) {
    app.webhooks.emit(event, told(request)).await;
}

/// What a webhook is told about a request.
fn told(request: &BookRequest) -> serde_json::Value {
    serde_json::json!({
            "id": request.id,
            "title": request.title,
            "author": request.author,
            "kind": request.kind,
            "state": request.state,
            "book_id": request.book.as_ref().map(|book| &book.id),
    })
}

/// Books asked for: your own, or everyone's for administrators
#[utoipa::path(get, path = "/requests", tag = "requests", params(RequestsQuery),
    responses((status = 200, body = RequestPage)))]
pub async fn list(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<RequestsQuery>,
) -> Result<Private<RequestPage>> {
    requests::list(&app.db, &viewer, query.open.unwrap_or(true), query.page.unwrap_or(0)).await.map(Private)
}

/// Ask for a book
///
/// One person can have 20 requests waiting.
#[utoipa::path(post, path = "/requests", tag = "requests", request_body = CreateRequest,
    responses((status = 200, body = BookRequest), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<CreateRequest>,
) -> Result<Private<BookRequest>> {
    let new = NewRequest { title: body.title, author: body.author, kind: body.kind, note: body.note };
    let request = requests::create(&app.db, &viewer, new).await?;
    app.webhooks.emit_for(&viewer.user_id, Event::RequestCreated, told(&request)).await;
    Ok(Private(request))
}

/// Withdraw one of your requests, or clear an answered one
#[utoipa::path(delete, path = "/requests/{id}", tag = "requests", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn remove(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    requests::remove(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// How many requests are waiting for an answer
#[utoipa::path(get, path = "/requests/waiting", tag = "requests",
    responses((status = 200, body = WaitingRequests), (status = 403, body = ErrorBody)))]
pub async fn waiting(State(app): State<Shared>, _: Admin) -> Result<Private<WaitingRequests>> {
    Ok(Private(WaitingRequests { open: requests::waiting(&app.db).await? }))
}

/// How many of your requests have an answer you haven't been shown
#[utoipa::path(get, path = "/requests/unread", tag = "requests",
    responses((status = 200, body = UnreadAnswers)))]
pub async fn unread(State(app): State<Shared>, viewer: Viewer) -> Result<Private<UnreadAnswers>> {
    Ok(Private(UnreadAnswers { unread: requests::unread(&app.db, &viewer).await? }))
}

/// Say which answers to your requests you have been shown
#[utoipa::path(post, path = "/requests/seen", tag = "requests", request_body = SeenRequests,
    responses((status = 204), (status = 422, body = ErrorBody)))]
pub async fn seen(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<SeenRequests>,
) -> Result<StatusCode> {
    requests::seen(&app.db, &viewer, &body.ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Decline a request, saying why
#[utoipa::path(post, path = "/requests/{id}/decline", tag = "requests", params(("id" = String, Path)),
    request_body = DeclineRequest,
    responses((status = 200, body = BookRequest), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn decline(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<DeclineRequest>,
) -> Result<Private<BookRequest>> {
    let request = requests::decline(&app.db, &admin, &id, &body.reason).await?;
    record(&app, &admin, "request.declined", &id, &client).await;
    announce(&app, Event::RequestAnswered, &request).await;
    notify::request_answered(&app, &admin.user_id, &id).await;
    Ok(Private(request))
}

/// Mark a request fulfilled
#[utoipa::path(post, path = "/requests/{id}/fulfil", tag = "requests", params(("id" = String, Path)),
    request_body = FulfilRequest,
    responses((status = 200, body = BookRequest), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn fulfil(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<FulfilRequest>,
) -> Result<Private<BookRequest>> {
    let request = requests::fulfil(&app.auth, &app.db, &admin, &id, body.work_id.as_deref()).await?;
    record(&app, &admin, "request.fulfilled", &id, &client).await;
    announce(&app, Event::RequestAnswered, &request).await;
    notify::request_answered(&app, &admin.user_id, &id).await;
    Ok(Private(request))
}

/// Books that could answer a request
///
/// Only those in the format asked for, in a library the person who asked can see.
#[utoipa::path(get, path = "/requests/{id}/books", tag = "requests",
    params(("id" = String, Path), CandidateQuery),
    responses((status = 200, body = [RequestCandidate]), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn books(
    State(app): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
    Query(query): Query<CandidateQuery>,
) -> Result<Private<Vec<RequestCandidate>>> {
    let (person, kind) = requests::requester(&app.auth, &app.db, &id).await?;
    requests::candidates(&app.db, &person, kind, &query.q).await.map(Private)
}
