//! Libraries on a WebDAV server, against a stand-in for one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::support::{Reply, Server, audio, epub};

/// "ann:very-secret" and "ann:changed-secret", as Basic authentication writes them.
const FIRST: &str = "Basic YW5uOnZlcnktc2VjcmV0";
const SECOND: &str = "Basic YW5uOmNoYW5nZWQtc2VjcmV0";

#[derive(Default)]
struct Stored {
    /// By path below `/dav/`.
    files: BTreeMap<String, Vec<u8>>,
    sign_in: &'static str,
    /// Answers every request with an error.
    down: bool,
    /// Folders that answer with an error.
    broken: Vec<String>,
    /// Ignores the `Range` header.
    whole_only: bool,
    /// Files whose downloads fail.
    withheld: bool,
    requests: usize,
    /// Files sent whole, by name.
    whole_reads: Vec<String>,
}

#[derive(Clone)]
struct Dav(Arc<Mutex<Stored>>);

impl Dav {
    async fn start() -> (Self, String) {
        let dav = Self(Arc::new(Mutex::new(Stored { sign_in: FIRST, ..Stored::default() })));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/dav", listener.local_addr().unwrap());
        let router = Router::new().fallback(answer).with_state(dav.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (dav, address)
    }

    fn set(&self, change: impl FnOnce(&mut Stored)) {
        change(&mut self.0.lock().unwrap());
    }

    fn put(&self, name: &str, make: impl FnOnce(&std::path::Path)) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name.rsplit('/').next().unwrap());
        make(&path);
        let bytes = std::fs::read(path).unwrap();
        self.set(|s| {
            s.files.insert(name.to_owned(), bytes);
        });
    }
}

fn entry(path: &str, size: Option<usize>) -> String {
    let href = format!("/dav/{}", path.replace(' ', "%20"));
    let properties = match size {
        Some(size) => format!(
            "<d:resourcetype/><d:getcontentlength>{size}</d:getcontentlength>\
             <d:getlastmodified>Thu, 01 Jan 2026 00:00:00 GMT</d:getlastmodified>"
        ),
        None => "<d:resourcetype><d:collection/></d:resourcetype>".to_owned(),
    };
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{properties}</d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn properties(stored: &Stored, path: &str, depth: &str) -> Response {
    let folder = path.trim_end_matches('/');
    let below = if folder.is_empty() { String::new() } else { format!("{folder}/") };
    let inside: Vec<&String> = stored.files.keys().filter(|name| name.starts_with(&below)).collect();
    let mut found = Vec::new();
    if let Some(bytes) = stored.files.get(folder) {
        found.push(entry(folder, Some(bytes.len())));
    } else if folder.is_empty() || !inside.is_empty() {
        found.push(entry(&below, None));
        if depth == "1" {
            let mut folders = BTreeSet::new();
            for name in inside {
                match name[below.len()..].split_once('/') {
                    Some((child, _)) => {
                        folders.insert(format!("{below}{child}/"));
                    }
                    None => found.push(entry(name, Some(stored.files[name].len()))),
                }
            }
            found.extend(folders.iter().map(|child| entry(child, None)));
        }
    } else {
        return StatusCode::NOT_FOUND.into_response();
    }
    let body = format!("<d:multistatus xmlns:d=\"DAV:\">{}</d:multistatus>", found.concat());
    (StatusCode::MULTI_STATUS, body).into_response()
}

async fn answer(State(dav): State<Dav>, request: HttpRequest) -> Response {
    let mut stored = dav.0.lock().unwrap();
    stored.requests += 1;
    let headers = request.headers();
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    if stored.down {
        return (StatusCode::INTERNAL_SERVER_ERROR, "details of the server").into_response();
    }
    if text(header::AUTHORIZATION) != Some(stored.sign_in) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(path) = request.uri().path().strip_prefix("/dav/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = path.replace("%20", " ");
    if request.method().as_str() == "PROPFIND" {
        if stored.broken.iter().any(|folder| path.trim_end_matches('/') == folder) {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        let depth = headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("infinity");
        return properties(&stored, &path, depth);
    }
    if request.method() != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(bytes) = stored.files.get(&path).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if stored.withheld {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let range = text(header::RANGE).and_then(|v| v.strip_prefix("bytes="));
    match range.and_then(|r| r.split_once('-')).filter(|_| !stored.whole_only) {
        Some((start, end)) => {
            let start: usize = start.parse().unwrap();
            let end = end.parse::<usize>().map_or(bytes.len(), |last| (last + 1).min(bytes.len()));
            let part = [(header::CONTENT_RANGE, format!("bytes {start}-{}/{}", end - 1, bytes.len()))];
            (StatusCode::PARTIAL_CONTENT, part, bytes[start..end].to_vec()).into_response()
        }
        None => {
            stored.whole_reads.push(path);
            bytes.into_response()
        }
    }
}

async fn server() -> Server {
    let server = Server::new().await;
    server.restart(|c| c.outbound_allow = vec!["127.0.0.1".into(), String::new()]).await
}

fn settings(address: &str) -> Value {
    json!({ "address": address, "username": "ann", "password": "very-secret" })
}

async fn scanned(server: &Server) -> Value {
    let job = server.jobs().await[0].clone();
    server.wait_for_job(job["id"].as_str().unwrap()).await
}

fn fill(dav: &Dav) {
    dav.put("Ann/High Tides/01.mp3", |p| audio(p, 2, &[("album", "Tides"), ("artist", "Ann")]));
    dav.put("Bo/Reeds.epub", |p| epub(p, "Reeds", "Bo"));
}

/// More of the audiobook, for tests that need several files to fail: one bad file alone
/// does not get a server left alone.
fn more_tracks(dav: &Dav) {
    for n in 2..=6 {
        let tags = [("album", "Tides"), ("artist", "Ann")];
        dav.put(&format!("Ann/High Tides/0{n}.mp3"), |p| audio(p, 2, &tags));
    }
}

async fn tracks(server: &Server) -> Vec<String> {
    let works = server.works("sort=title").await;
    let tides = works.iter().find(|w| w["title"] == "Tides").unwrap();
    let work = server.get(&format!("/works/{}", tides["id"].as_str().unwrap())).await.ok();
    let files = work["editions"][0]["files"].as_array().unwrap();
    files.iter().map(|f| f["id"].as_str().unwrap().to_owned()).collect()
}

async fn created(server: &Server, address: &str) -> Value {
    let body = json!({ "name": "Remote", "webdav": settings(address) });
    let library = server.post("/libraries", body).await.ok();
    let job = scanned(server).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(job["progress"]["added"], 2, "{job}");
    library
}

/// The first file of the audiobook.
async fn track(server: &Server) -> String {
    let works = server.works("sort=title").await;
    let tides = works.iter().find(|w| w["title"] == "Tides").unwrap();
    let work = server.get(&format!("/works/{}", tides["id"].as_str().unwrap())).await.ok();
    work["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned()
}

async fn stream(server: &Server, file: &str, range: &str) -> Reply {
    let request = axum::http::Request::get(format!("/api/v1/files/{file}/stream"))
        .header("authorization", format!("Bearer {}", server.admin))
        .header("range", range)
        .body(axum::body::Body::empty())
        .unwrap();
    server.raw(request).await
}

async fn library(server: &Server) -> Value {
    server.get("/libraries").await.ok()[0].clone()
}

#[tokio::test]
async fn a_library_can_live_on_a_webdav_server() {
    let (dav, address) = Dav::start().await;
    fill(&dav);
    let server = server().await;
    let made = created(&server, &address).await;
    let location = &made["locations"][0];
    assert_eq!(location["kind"], "webdav");
    assert_eq!(location["path"], address.as_str());
    assert!(!made.to_string().contains("very-secret"));
    // Only the EPUB was downloaded; the audio was read in parts.
    assert_eq!(dav.0.lock().unwrap().whole_reads, ["Bo/Reeds.epub"]);

    // The database holds the password in no readable form.
    for file in ["shelfphonic.db", "shelfphonic.db-wal"] {
        let bytes = std::fs::read(server.data().join(file)).unwrap_or_default();
        assert!(!bytes.windows(11).any(|part| part == b"very-secret"), "{file}");
    }

    let id = made["id"].as_str().unwrap();
    dav.set(|s| s.whole_reads.clear());
    let job = server.scan_with(id, json!({})).await;
    assert_eq!(job["progress"]["unchanged"], 2, "{job}");

    let file = track(&server).await;
    let original = dav.0.lock().unwrap().files["Ann/High Tides/01.mp3"].clone();
    let reply = stream(&server, &file, "bytes=10-19").await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(reply.bytes, original[10..20]);
    assert!(dav.0.lock().unwrap().whole_reads.is_empty());

    // A file taken away is noticed; the server answered.
    let kept = dav.0.lock().unwrap().files["Bo/Reeds.epub"].clone();
    dav.set(|s| {
        s.files.remove("Bo/Reeds.epub");
    });
    let job = server.scan_with(id, json!({})).await;
    assert_eq!(job["progress"]["missing"], 1, "{job}");
    dav.set(|s| {
        s.files.insert("Bo/Reeds.epub".into(), kept);
    });
    server.scan_with(id, json!({})).await;

    // A new sign-in is tried before it replaces the old one.
    dav.set(|s| s.sign_in = SECOND);
    let job = server.scan_with(id, json!({})).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job.to_string().contains("refused the user name or password"), "{job}");
    assert_eq!(self::library(&server).await["missing_count"], 0);
    let login = format!("/libraries/{id}/locations/{}/login", location["id"].as_str().unwrap());
    let wrong = json!({ "username": "ann", "password": "guess" });
    server.put(&login, wrong).await.fails(422, "webdav_unreachable");
    server.put(&login, json!({ "username": "ann", "password": "changed-secret" })).await.ok();
    assert_eq!(scanned(&server).await["state"], "completed");

    // The copies go with the folder.
    let cache = server.data().join("cache").join(location["id"].as_str().unwrap());
    assert!(cache.is_dir());
    server.delete(&format!("/libraries/{id}/locations/{}", location["id"].as_str().unwrap())).await.ok();
    assert!(!cache.exists());
    assert!(server.works("").await.is_empty());
}

#[tokio::test]
async fn a_server_without_ranges_still_works_and_is_asked_for_a_file_once() {
    let (dav, address) = Dav::start().await;
    fill(&dav);
    dav.set(|s| s.whole_only = true);
    let server = server().await;
    created(&server, &address).await;
    let file = track(&server).await;
    let original = dav.0.lock().unwrap().files["Ann/High Tides/01.mp3"].clone();
    for (range, expected) in [("bytes=10-19", &original[10..20]), ("bytes=30-", &original[30..])] {
        let reply = stream(&server, &file, range).await;
        assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(reply.bytes, expected);
    }
    // Once to find out that parts are not to be had, and once to keep.
    let reads = dav.0.lock().unwrap().whole_reads.clone();
    let track_reads = reads.iter().filter(|name| name.ends_with(".mp3")).count();
    assert!(track_reads <= 2, "{reads:?}");
}

#[tokio::test]
async fn an_outage_marks_nothing_missing_and_the_server_is_left_alone() {
    let (dav, address) = Dav::start().await;
    fill(&dav);
    more_tracks(&dav);
    let server = server().await;
    let id = created(&server, &address).await["id"].as_str().unwrap().to_owned();
    let before = server.works("sort=title").await;
    let files = tracks(&server).await;
    let file = files[0].clone();
    let unchanged = async || {
        assert_eq!(server.works("sort=title").await, before);
        assert_eq!(library(&server).await["missing_count"], 0);
    };

    // One folder fails: what is in it stays as it was.
    dav.set(|s| s.broken = vec!["Ann".into()]);
    let job = server.scan_with(&id, json!({})).await;
    assert_eq!(job["progress"]["missing"], 0, "{job}");
    assert_eq!(job["progress"]["unreadable_folders"], 1, "{job}");
    unchanged().await;

    // The whole server fails.
    dav.set(|s| {
        s.broken.clear();
        s.down = true;
    });
    let job = server.scan_with(&id, json!({})).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job.to_string().contains("status 500") && !job.to_string().contains("details"), "{job}");
    unchanged().await;
    assert_eq!(library(&server).await["locations"][0]["status"], "offline");

    // It keeps failing: it is no longer asked, and that is said.
    for other in &files[1..] {
        assert_eq!(stream(&server, other, "bytes=0-9").await.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    let asked = dav.0.lock().unwrap().requests;
    let reply = stream(&server, &file, "bytes=0-9").await;
    assert!(String::from_utf8_lossy(&reply.bytes).contains("left alone"));
    reply.fails(503, "storage_resting");
    assert_eq!(dav.0.lock().unwrap().requests, asked);
    let location = library(&server).await["locations"][0].clone();
    assert!(location["left_alone"]["retry_in_seconds"].as_u64().unwrap() > 0, "{location}");
    assert!(location["left_alone"]["reason"].as_str().unwrap().contains("500"), "{location}");
    unchanged().await;

    // Asking for a scan tries it at once.
    dav.set(|s| s.down = false);
    let job = server.scan_with(&id, json!({})).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert!(library(&server).await["locations"][0]["left_alone"].is_null());
    assert_eq!(stream(&server, &file, "bytes=0-9").await.status, StatusCode::PARTIAL_CONTENT);
}

#[tokio::test]
async fn a_server_that_lists_but_fails_every_download_is_found_out() {
    let (dav, address) = Dav::start().await;
    fill(&dav);
    more_tracks(&dav);
    let server = server().await;
    let id = created(&server, &address).await["id"].as_str().unwrap().to_owned();
    let before = server.works("sort=title").await;
    let files = tracks(&server).await;
    let file = files[0].clone();
    dav.set(|s| s.withheld = true);
    for other in &files[1..] {
        assert_eq!(stream(&server, other, "bytes=0-9").await.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    stream(&server, &file, "bytes=0-9").await.fails(503, "storage_resting");
    // A scan that cannot fetch leaves the books as they are.
    let _ = std::fs::remove_dir_all(server.data().join("cache"));
    let job = server.scan_with(&id, json!({ "full": true })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(server.works("sort=title").await, before);
}

#[tokio::test]
async fn refuses_folders_that_cannot_be_used() {
    let (dav, address) = Dav::start().await;
    fill(&dav);
    let server = server().await;
    let id = server.library("Books", "books").await;
    let add = format!("/libraries/{id}/webdav");

    for (change, said) in [
        (("address", format!("{address}/nothing")), "no such folder"),
        (("password", "wrong".to_owned()), "refused the user name or password"),
        (("address", "http://93.184.216.34/dav".to_owned()), "https://"),
        (("address", "http://169.254.169.254/".to_owned()), "isn't allowed"),
    ] {
        let mut wrong = settings(&address);
        wrong[change.0] = change.1.into();
        let reply = server.post(&add, wrong).await;
        let text = String::from_utf8_lossy(&reply.bytes).into_owned();
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains(said), "{said}: {text}");
    }

    server.post(&add, settings(&address)).await.ok();
    scanned(&server).await;
    let again = json!({ "address": format!("{address}/"), "username": "ann", "password": "very-secret" });
    server.post(&add, again).await.fails(409, "webdav_added");

    let user = server.user("reader", &[&id], true).await;
    let reply = server.send(Method::POST, &add, &user, Some(settings(&address))).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(!server.send(Method::GET, "/libraries", &user, None).await.ok().to_string().contains(&address));

    // Without permission for it, a private address is refused.
    let server = server.restart(|_| {}).await;
    let reply = server.post(&add, settings(&address)).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
}
