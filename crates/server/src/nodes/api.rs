//! `/node/v1`, for the configured nodes alone. Each takes its own token, and nothing else
//! opens it. It answers 404 unless nodes are configured.

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use std::sync::Arc;

use super::wire::{Heartbeat, Open, Opened, Report, Verdict, Welcome};
use crate::App;
use crate::auth::secrets_match;
use crate::error::{AppError, Result};

/// A caller who holds the token of one of the nodes.
struct Node(usize);

impl FromRequestParts<Arc<App>> for Node {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        let Some(primary) = &app.nodes.0 else { return Err(StatusCode::NOT_FOUND.into_response()) };
        let given = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        // Every node is compared, so that the time taken says nothing about which matched.
        let mut found = None;
        for (at, spec) in primary.specs.iter().enumerate() {
            if given.is_some_and(|given| secrets_match(&spec.token, given)) {
                found = Some(at);
            }
        }
        found.map(Node).ok_or_else(|| {
            tracing::warn!("a request to the node API without a node's token was refused");
            // The header tells the node that it was refused, and not the client it asks for.
            let challenge = [(header::WWW_AUTHENTICATE, "Bearer")];
            (challenge, AppError::unauthorized()).into_response()
        })
    }
}

async fn heartbeat(
    State(app): State<Arc<App>>,
    Node(node): Node,
    Json(beat): Json<Heartbeat>,
) -> Result<Json<Welcome>> {
    super::heartbeat(&app, node, beat).map(Json)
}

async fn open(State(app): State<Arc<App>>, Node(node): Node, Json(body): Json<Open>) -> Result<Json<Opened>> {
    super::open(&app, node, &body.ticket).await.map(Json)
}

async fn report(State(app): State<Arc<App>>, Node(node): Node, Json(body): Json<Report>) -> Json<Verdict> {
    Json(super::report(&app, node, body).await)
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/heartbeat", post(heartbeat))
        .route("/open", post(open))
        .route("/report", post(report))
        .fallback(|| async { StatusCode::NOT_FOUND })
}
