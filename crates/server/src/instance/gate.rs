//! Stands in front of every API: a suspended server answers nothing, and past its monthly
//! transfer limit no books are sent. Also spaces them out under a bandwidth limit.

use std::sync::Arc;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;

use crate::App;
use crate::error::AppError;
use crate::tap::{self, Seen};

/// Pieces no larger than this are paced, so that a slow limit still sends steadily.
const PIECE: usize = 16 * 1024;

/// What answers whether or not the server is suspended.
pub fn always_open(path: &str) -> bool {
    path.starts_with("/management/")
        // Nodes must hear that what they are sending is to stop.
        || path.starts_with("/node/")
        || path.starts_with("/health/")
        || path == "/metrics"
        // What the sign-in page needs to say why nothing else works.
        || path == "/api/v1/instance"
        || path == "/api/v1/instance/logo"
}

/// Whether a response carries a book, a page of one or audio. Anything that isn't known to
/// be something else counts, so that a new way of sending files is limited from the start.
fn carries_a_file(route: &str, response: &Response) -> bool {
    if !response.status().is_success() {
        return false;
    }
    let Some(kind) = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let kind = kind.split(';').next().unwrap_or_default().trim();
    // A chapter is the book itself, though it is sent as plain text.
    if route.ends_with("/book/resource") {
        return true;
    }
    if kind.starts_with("image/") && route.contains("cover") {
        return false;
    }
    // Lists and settings, which someone needs to see why nothing plays.
    let data = kind.ends_with("/json")
        || kind.ends_with("+json")
        || matches!(
            kind,
            "application/atom+xml"
                | "application/opensearchdescription+xml"
                | "application/xml"
                | "text/xml"
                | "text/plain"
        );
    !data
}

pub async fn gate(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if always_open(path) {
        return next.run(request).await;
    }
    let settings = app.instance.settings();
    if let Some(suspension) = &settings.suspension {
        return AppError::suspended(suspension.message.as_deref()).into_response();
    }
    let route = request.extensions().get::<MatchedPath>().map(|p| p.as_str().to_owned());
    let asks_only = request.method() == Method::HEAD;
    let response = next.run(request).await;
    let file = !asks_only && route.is_some_and(|route| carries_a_file(&route, &response));
    if file && app.instance.transfer_exceeded() {
        return AppError::transfer_limit().into_response();
    }
    let response =
        if file && settings.limits.max_bytes_per_second.is_some() { paced(&app, response) } else { response };
    // What is already being sent ends when the server is suspended or the limit is reached.
    tap::watch(response, move |seen| {
        let over = matches!(seen, Seen::Asking)
            && (app.instance.suspended() || (file && app.instance.transfer_exceeded()));
        over.then(|| std::io::Error::other("this server may not send any more"))
    })
}

fn paced(app: &Arc<App>, mut response: Response) -> Response {
    // Kept, because a body sent in pieces no longer says how long it is.
    if !response.headers().contains_key(header::CONTENT_LENGTH)
        && let Some(length) = response.body().size_hint().exact()
    {
        response.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    let app = app.clone();
    response.map(|body| {
        let pieces = body
            .into_data_stream()
            .flat_map(|frame| {
                let pieces: Vec<Result<Bytes, axum::Error>> = match frame {
                    Ok(mut bytes) => std::iter::from_fn(|| {
                        (!bytes.is_empty()).then(|| Ok(bytes.split_to(bytes.len().min(PIECE))))
                    })
                    .collect(),
                    Err(error) => vec![Err(error)],
                };
                futures::stream::iter(pieces)
            })
            .then(move |piece| {
                let app = app.clone();
                async move {
                    if let Ok(bytes) = &piece {
                        app.instance.pace(bytes.len()).await;
                    }
                    piece
                }
            });
        Body::from_stream(pieces)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chapter_counts_as_the_book_and_lists_do_not() {
        let sent = |kind| Response::builder().header(header::CONTENT_TYPE, kind).body(Body::empty()).unwrap();
        let text = sent("text/plain; charset=utf-8");
        assert!(carries_a_file("/api/v1/editions/{id}/book/resource", &text));
        assert!(!carries_a_file("/api/koreader/users/auth", &text));
        assert!(!carries_a_file("/api/v1/works", &sent("application/json")));
    }
}
