//! Serves the compiled web client and sets browser security headers.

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

pub fn with_client(api: Router) -> Router {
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
    api.fallback(client)
        .layer(CompressionLayer::new().compress_when(compressible))
        .layer(set(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(set(header::REFERRER_POLICY, "same-origin"))
        // The page itself carries a stricter policy with hashes for its boot script.
        .layer(set(
            header::CONTENT_SECURITY_POLICY,
            "frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'",
        ))
}

pub async fn client(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if let Some(file) = Client::get(path) {
        // Files under _app/immutable have content hashes in their names.
        let cache = if path.starts_with("_app/immutable/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        let kind = mime_guess::from_path(path).first_or_octet_stream();
        let mut response =
            ([(header::CONTENT_TYPE, kind.as_ref()), (header::CACHE_CONTROL, cache)], file.data)
                .into_response();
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
            page.data,
        )
            .into_response(),
        Some(_) => StatusCode::NOT_FOUND.into_response(),
        None => (StatusCode::NOT_FOUND, "This server was built without the web client.").into_response(),
    }
}
