//! Serves the compiled web client and sets browser security headers.

use std::sync::Arc;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::set_header::SetResponseHeaderLayer;

#[derive(RustEmbed)]
#[folder = "../../web/build"]
#[allow_missing = true]
struct Client;

const WORKER: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'";

/// `origins` are those of the streaming nodes, which the page must be allowed to play from.
pub fn with_client(api: Router, origins: Vec<String>) -> Router {
    let set = |name, value| SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value));
    // Media is already compressed, and compressing it would break byte ranges.
    let compressible = SizeAbove::new(1024)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::const_new("audio/"))
        .and(NotForContentType::const_new("video/"))
        .and(NotForContentType::const_new("application/epub+zip"))
        .and(NotForContentType::const_new("application/pdf"))
        .and(NotForContentType::const_new("application/x-mobipocket-ebook"))
        .and(NotForContentType::const_new("application/vnd.amazon"))
        .and(NotForContentType::const_new("application/vnd.comicbook+zip"))
        .and(NotForContentType::const_new("application/zip"))
        .and(NotForContentType::const_new("application/x-zip-compressed-fb2"))
        .and(NotForContentType::const_new("application/octet-stream"));
    let origins: Arc<[String]> = origins.into();
    api.fallback(move |uri: Uri| client(uri, origins.clone()))
        .layer(CompressionLayer::new().compress_when(compressible))
        .layer(set(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(set(header::REFERRER_POLICY, "same-origin"))
        // The page itself carries a stricter policy with hashes for its boot script.
        .layer(set(
            header::CONTENT_SECURITY_POLICY,
            "frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'",
        ))
}

/// Lets the page's own policy, which is in the page, reach the nodes too.
fn allowing(page: std::borrow::Cow<'static, [u8]>, origins: &[String]) -> std::borrow::Cow<'static, [u8]> {
    if origins.is_empty() {
        return page;
    }
    let origins = origins.join(" ");
    let text = String::from_utf8_lossy(&page);
    let wider = format!("connect-src 'self' {origins}; media-src 'self' {origins}");
    text.replacen("connect-src 'self'", &wider, 1).into_bytes().into()
}

pub async fn client(uri: Uri, origins: Arc<[String]>) -> Response {
    let path = uri.path().trim_start_matches('/');
    if let Some(file) = Client::get(path) {
        // Files under _app/immutable have content hashes in their names.
        let cache = if path.starts_with("_app/immutable/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        let kind = mime_guess::from_path(path).first_or_octet_stream();
        let data = if path == "index.html" { allowing(file.data, &origins) } else { file.data };
        let mut response =
            ([(header::CONTENT_TYPE, kind.as_ref()), (header::CACHE_CONTROL, cache)], data).into_response();
        // A worker takes its policy from its own script, not from the page. This one parses
        // files nobody vouches for.
        if path.rsplit('/').next().is_some_and(|name| name.starts_with("pdf.worker")) {
            response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(WORKER));
        }
        return response;
    }
    // Anything that isn't a file is a page for the client's own router.
    match Client::get("index.html") {
        Some(page) if !path.starts_with("_app/") => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")],
            allowing(page.data, &origins),
        )
            .into_response(),
        Some(_) => StatusCode::NOT_FOUND.into_response(),
        None => (StatusCode::NOT_FOUND, "This server was built without the web client.").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_may_play_from_the_nodes_only_when_there_are_some() {
        let page: &[u8] = b"<meta content=\"default-src 'self'; connect-src 'self'; object-src 'none'\">";
        assert_eq!(allowing(page.into(), &[]), page);
        let wider = allowing(page.into(), &["https://eu.example.com".to_owned()]);
        assert_eq!(
            String::from_utf8_lossy(&wider),
            "<meta content=\"default-src 'self'; connect-src 'self' https://eu.example.com; \
             media-src 'self' https://eu.example.com; object-src 'none'\">"
        );
    }
}
