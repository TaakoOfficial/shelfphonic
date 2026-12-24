//! Libraries in a bucket, against a stand-in for an S3 server. The protocol itself is tested
//! against a real one in the storage crate.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use shelfphonic_server::db;

use crate::support::{Server, audio, epub, m4b};

#[derive(Default)]
struct Stored {
    objects: BTreeMap<String, Vec<u8>>,
    access_key: String,
    /// Objects that can be listed but not fetched.
    withheld: Vec<String>,
    /// Requests for a whole object, by name.
    whole_reads: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Bucket(Arc<Mutex<Stored>>);

impl Bucket {
    /// Starts a server holding a bucket named `books`.
    pub(crate) async fn start() -> (Self, String) {
        let bucket = Self(Arc::new(Mutex::new(Stored { access_key: "first".into(), ..Stored::default() })));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(answer).with_state(bucket.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (bucket, address)
    }

    /// The names of the objects fetched whole, once for each time.
    pub(crate) fn whole_reads(&self) -> Vec<String> {
        self.0.lock().unwrap().whole_reads.clone()
    }

    pub(crate) fn put(&self, name: &str, make: impl FnOnce(&std::path::Path)) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name.rsplit('/').next().unwrap());
        make(&path);
        self.0.lock().unwrap().objects.insert(name.to_owned(), std::fs::read(path).unwrap());
    }
}

fn refused(status: StatusCode, code: &str) -> Response {
    (status, format!("<Error><Code>{code}</Code></Error>")).into_response()
}

async fn answer(State(bucket): State<Bucket>, request: HttpRequest) -> Response {
    let (head, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let request = HttpRequest::from_parts(head, axum::body::Body::empty());
    let mut stored = bucket.0.lock().unwrap();
    let headers = request.headers();
    let signed_by = format!("Credential={}/", stored.access_key);
    if !headers.get(header::AUTHORIZATION).is_some_and(|v| v.to_str().unwrap().contains(&signed_by)) {
        return refused(StatusCode::FORBIDDEN, "InvalidAccessKeyId");
    }
    let path = request.uri().path().trim_start_matches('/');
    let (name, key) = path.split_once('/').unwrap_or((path, ""));
    if name != "books" {
        return refused(StatusCode::NOT_FOUND, "NoSuchBucket");
    }
    if key.is_empty() {
        let query = request.uri().query().unwrap_or_default().replace("%2F", "/");
        let prefix = query.split('&').find_map(|part| part.strip_prefix("prefix=")).unwrap_or_default();
        let contents: String = stored
            .objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, bytes)| {
                format!(
                    "<Contents><Key>{key}</Key><Size>{}</Size><ETag>\"1\"</ETag>\
                     <LastModified>2026-01-01T00:00:00.000Z</LastModified></Contents>",
                    bytes.len()
                )
            })
            .collect();
        return format!("<ListBucketResult><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>")
            .into_response();
    }
    let key = key.replace("%20", " ");
    if request.method() == Method::PUT {
        stored.objects.insert(key, body.to_vec());
        return [(header::ETAG, "\"1\"")].into_response();
    }
    if request.method() == Method::DELETE {
        stored.objects.remove(&key);
        return StatusCode::NO_CONTENT.into_response();
    }
    let Some(bytes) = stored.objects.get(&key).cloned() else {
        return refused(StatusCode::NOT_FOUND, "NoSuchKey");
    };
    if stored.withheld.contains(&key) && request.method() == Method::GET {
        return refused(StatusCode::FORBIDDEN, "AccessDenied");
    }
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()?.strip_prefix("bytes="));
    let described = [
        (header::LAST_MODIFIED, "Thu, 01 Jan 2026 00:00:00 GMT".to_owned()),
        (header::ETAG, "\"1\"".to_owned()),
    ];
    if request.method() == Method::HEAD {
        return (described, [(header::CONTENT_LENGTH, bytes.len().to_string())]).into_response();
    }
    match range.and_then(|r| r.split_once('-')) {
        Some((start, end)) => {
            let start: usize = start.parse().unwrap();
            let end = end.parse::<usize>().map_or(bytes.len(), |last| (last + 1).min(bytes.len()));
            let part = [(header::CONTENT_RANGE, format!("bytes {start}-{}/{}", end - 1, bytes.len()))];
            (StatusCode::PARTIAL_CONTENT, described, part, bytes[start..end].to_vec()).into_response()
        }
        None => {
            stored.whole_reads.push(key);
            (described, bytes).into_response()
        }
    }
}

pub(crate) async fn server() -> Server {
    let mut server = Server::new().await;
    server = server.restart(|c| c.outbound_allow = vec!["127.0.0.1".into(), String::new()]).await;
    server
}

pub(crate) fn settings(endpoint: &str) -> Value {
    json!({ "endpoint": endpoint, "bucket": "books", "prefix": "audio/",
            "access_key": "first", "secret_key": "very-secret" })
}

pub(crate) async fn scanned(server: &Server) -> Value {
    let job = server.jobs().await[0].clone();
    server.wait_for_job(job["id"].as_str().unwrap()).await
}

#[tokio::test]
async fn a_library_can_live_in_a_bucket() {
    let (bucket, endpoint) = Bucket::start().await;
    bucket.put("audio/Ann/Tides/01.mp3", |p| audio(p, 2, &[("album", "Tides"), ("artist", "Ann")]));
    bucket.put("audio/Bo/Reeds.epub", |p| epub(p, "Reeds", "Bo"));
    bucket.put("elsewhere/Ignored.epub", |p| epub(p, "Ignored", "Cy"));
    let server = server().await;

    let body = json!({ "name": "Remote", "s3": settings(&endpoint) });
    let library = server.post("/libraries", body).await.ok();
    let location = &library["locations"][0];
    assert_eq!(location["kind"], "s3");
    let shown = format!("s3://{}/books/audio", endpoint.trim_start_matches("http://"));
    assert_eq!(location["path"], shown.as_str());
    assert!(!library.to_string().contains("very-secret"));
    let job = scanned(&server).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(job["progress"]["added"], 2, "{job}");

    // Only the EPUB was downloaded; the audio was read in parts.
    assert_eq!(bucket.0.lock().unwrap().whole_reads, ["audio/Bo/Reeds.epub"]);

    // The database holds neither key in the clear.
    let database = std::fs::read(server.data().join("shelfphonic.db")).unwrap();
    let log = std::fs::read(server.data().join("shelfphonic.db-wal")).unwrap_or_default();
    for file in [database, log] {
        assert!(!file.windows(11).any(|part| part == b"very-secret"));
    }

    // Unchanged files are not fetched again.
    bucket.0.lock().unwrap().whole_reads.clear();
    let id = library["id"].as_str().unwrap();
    let job = server.scan_with(id, json!({})).await;
    assert_eq!(job["progress"]["unchanged"], 2, "{job}");
    assert!(bucket.0.lock().unwrap().whole_reads.is_empty());

    // Playing asks the bucket for only the part wanted.
    let works = server.get("/works").await.ok();
    let tides = works["items"].as_array().unwrap().iter().find(|w| w["title"] == "Tides").unwrap();
    let work = server.get(&format!("/works/{}", tides["id"].as_str().unwrap())).await.ok();
    let file = work["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();
    let request = axum::http::Request::get(format!("/api/v1/files/{file}/stream"))
        .header("authorization", format!("Bearer {}", server.admin))
        .header("range", "bytes=10-19")
        .body(axum::body::Body::empty())
        .unwrap();
    let reply = server.raw(request).await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    let original = bucket.0.lock().unwrap().objects["audio/Ann/Tides/01.mp3"].clone();
    assert_eq!(reply.bytes, original[10..20]);
    assert!(bucket.0.lock().unwrap().whole_reads.is_empty());

    // New keys are tried before they replace the old ones.
    bucket.0.lock().unwrap().access_key = "second".into();
    let job = server.scan_with(id, json!({})).await;
    assert_eq!(job["state"], "failed", "{job}");
    let keys = format!("/libraries/{id}/locations/{}/keys", location["id"].as_str().unwrap());
    let body = json!({ "access_key": "wrong", "secret_key": "x" });
    let reply = server.put(&keys, body).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let body = json!({ "access_key": "second", "secret_key": "very-secret" });
    server.put(&keys, body).await.ok();
    let job = scanned(&server).await;
    assert_eq!(job["state"], "completed", "{job}");

    // The copies go with the folder.
    let cache = server.data().join("cache").join(location["id"].as_str().unwrap());
    assert!(cache.is_dir());
    let folder = format!("/libraries/{id}/locations/{}", location["id"].as_str().unwrap());
    server.delete(&folder).await.ok();
    assert!(!cache.exists());
    assert!(server.get("/works").await.ok()["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn books_in_a_bucket_can_be_read() {
    let (bucket, endpoint) = Bucket::start().await;
    bucket.put("audio/Bo/Reeds.epub", crate::reading::readable_epub);
    bucket.put("audio/Di/Paper.pdf", |p| std::fs::write(p, b"%PDF-1.4 paper").unwrap());
    let server = server().await;
    server.post("/libraries", json!({ "name": "Remote", "s3": settings(&endpoint) })).await.ok();
    assert_eq!(scanned(&server).await["state"], "completed");
    let works = server.works("sort=title").await;
    let edition = async |title: &str| {
        let work = works.iter().find(|w| w["title"] == title).unwrap();
        let detail = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        detail["editions"][0]["id"].as_str().unwrap().to_owned()
    };

    let words = edition("Text").await;
    assert_eq!(server.get(&format!("/editions/{words}/book")).await.ok()["format"], "epub");
    let chapter = server.get(&format!("/editions/{words}/book/resource?path=b.xhtml")).await;
    assert_eq!(chapter.status, StatusCode::OK);
    let paper = edition("Paper").await;
    let file = server.get(&format!("/editions/{paper}/book/file")).await;
    assert_eq!((file.status, file.bytes.as_slice()), (StatusCode::OK, &b"%PDF-1.4 paper"[..]));
}

/// The title, length and chapters of every audiobook in a library, and which have covers.
async fn audiobooks(server: &Server, library: &str) -> Vec<Value> {
    let works = server.get(&format!("/works?library={library}&sort=title")).await.ok();
    let mut found = Vec::new();
    for work in works["items"].as_array().unwrap() {
        let detail = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        let edition = &detail["editions"][0];
        assert!(edition["files"].as_array().unwrap().iter().all(|f| f["error"].is_null()), "{detail}");
        found.push(json!([
            detail["title"],
            detail["cover"].is_null(),
            edition["duration_ms"],
            edition["chapters"]
        ]));
    }
    found
}

#[tokio::test]
async fn reading_parts_finds_what_reading_the_whole_file_finds() {
    let (bucket, endpoint) = Bucket::start().await;
    let server = server().await;
    let books = ["Ursula/Darkness/book.m4b", "Ann/Tides/01.mp3", "Bo/Reeds/01.flac", "Cy/Sand/01.ogg"];
    for name in books {
        let file = server.media(&format!("local/{name}"));
        if name.ends_with("m4b") {
            m4b(&file);
        } else {
            audio(&file, 20, &[("album", name.split('/').nth(1).unwrap())]);
        }
        let bytes = std::fs::read(&file).unwrap();
        bucket.0.lock().unwrap().objects.insert(format!("audio/{name}"), bytes);
    }
    let local = server.library("Local", "local").await;
    let body = json!({ "name": "Remote", "s3": settings(&endpoint) });
    let remote = server.post("/libraries", body).await.ok()["id"].as_str().unwrap().to_owned();
    let job = scanned(&server).await;
    assert_eq!(job["state"], "completed", "{job}");

    let expected = audiobooks(&server, &local).await;
    assert_eq!(expected.len(), 4);
    assert_eq!(audiobooks(&server, &remote).await, expected);
    assert!(bucket.0.lock().unwrap().whole_reads.is_empty());
}

#[tokio::test]
async fn a_file_that_cannot_be_fetched_changes_nothing() {
    let (bucket, endpoint) = Bucket::start().await;
    bucket.put("audio/Ann/Tides/01.mp3", |p| audio(p, 2, &[("album", "High Tides"), ("artist", "Ann")]));
    let server = server().await;
    let body = json!({ "name": "Remote", "s3": settings(&endpoint) });
    let id = server.post("/libraries", body).await.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(scanned(&server).await["state"], "completed");
    let before = server.get("/works").await.ok()["items"].clone();
    let detail = format!("/works/{}", before[0]["id"].as_str().unwrap());
    let edition = server.get(&detail).await.ok()["editions"].clone();

    bucket.0.lock().unwrap().withheld.push("audio/Ann/Tides/01.mp3".into());
    // Without the copy, a full scan has to fetch it again.
    let _ = std::fs::remove_dir_all(server.data().join("cache"));
    let job = server.scan_with(&id, json!({ "full": true })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job.to_string().contains("left as they were"), "{job}");
    assert_eq!(server.get("/works").await.ok()["items"], before);
    assert_eq!(server.get(&detail).await.ok()["editions"], edition);
}

#[tokio::test]
async fn refuses_buckets_that_cannot_be_used() {
    let (_bucket, endpoint) = Bucket::start().await;
    let server = server().await;
    let id = server.library("Books", "books").await;
    let add = format!("/libraries/{id}/s3");

    let mut wrong = settings(&endpoint);
    wrong["bucket"] = "nothing".into();
    let reply = server.post(&add, wrong).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&reply.bytes).contains("no such bucket"));

    server.post(&add, settings(&endpoint)).await.ok();
    scanned(&server).await;
    assert_eq!(server.post(&add, settings(&endpoint)).await.status, StatusCode::CONFLICT);

    // A library is not created when its bucket fails.
    let mut wrong = settings(&endpoint);
    wrong["access_key"] = "wrong".into();
    let reply = server.post("/libraries", json!({ "name": "Other", "s3": wrong })).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(server.get("/libraries").await.ok().as_array().unwrap().len(), 1);

    let user = server.user("reader", &[&id], true).await;
    let reply = server.send(Method::POST, &add, &user, Some(settings(&endpoint))).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(!server.send(Method::GET, "/libraries", &user, None).await.ok().to_string().contains("s3://"));

    // Without permission for it, a private address is refused.
    let server = server.restart(|_| {}).await;
    let reply = server.post(&add, settings(&endpoint)).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&reply.bytes).contains("isn't allowed"));
}

fn keys(bucket: &Bucket) -> Vec<String> {
    bucket.0.lock().unwrap().objects.keys().cloned().collect()
}

#[tokio::test]
async fn encrypted_backups_go_to_a_bucket_and_old_ones_leave_it() {
    let (bucket, endpoint) = Bucket::start().await;
    let identity = age::pq::Identity::generate();
    let old = format!("safe/auto-1000000000000-{}.db.age", db::new_id());
    let others = ["safe/holiday.jpg".to_owned(), format!("safe/deeper/{}", &old[5..])];
    for key in others.iter().chain([&old]) {
        bucket.0.lock().unwrap().objects.insert(key.clone(), b"mine".to_vec());
    }
    let settings = |prune: bool| {
        let (endpoint, recipient) = (endpoint.clone(), identity.to_public().to_string());
        move |config: &mut shelfphonic_server::config::Config| {
            config.outbound_allow = vec!["127.0.0.1".into(), String::new()];
            config.backup_interval_hours = 24;
            config.backup_keep = 1;
            config.metrics_token = Some("backup-bucket-tests".into());
            config.backup_recipient = Some(recipient.clone());
            config.backup_s3_endpoint = Some(endpoint.clone());
            config.backup_s3_bucket = Some("books".into());
            config.backup_s3_prefix = "safe".into();
            config.backup_s3_access_key = Some("first".into());
            config.backup_s3_secret_key = Some("very-secret".into());
            config.backup_s3_prune = prune;
        }
    };

    // Told not to remove anything, it only adds.
    let server = Server::new().await.restart(settings(false)).await;
    uploaded(&server).await;
    let now = keys(&bucket);
    assert_eq!(now.len(), 4, "{now:?}");
    assert!(now.contains(&old));
    let copy = now.iter().find(|key| !others.contains(key) && **key != old).unwrap().clone();
    let snapshot =
        server.data().join("backups").join(copy.strip_prefix("safe/").unwrap().trim_end_matches(".age"));

    let encrypted = bucket.0.lock().unwrap().objects[&copy].clone();
    assert!(encrypted.starts_with(b"age-encryption.org/v1\n"));
    let decryptor = age::Decryptor::new(&encrypted[..]).unwrap();
    let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity)).unwrap();
    let mut restored = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut restored).unwrap();
    assert_eq!(restored, std::fs::read(&snapshot).unwrap());

    // Nothing of the encryption is left beside the snapshot.
    assert_eq!(std::fs::read_dir(snapshot.parent().unwrap()).unwrap().count(), 1);

    // The same copy is not sent again, and now the older one goes.
    let server = server.restart(settings(true)).await;
    uploaded(&server).await;
    for _ in 0..200 {
        if !keys(&bucket).contains(&old) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut expected = vec![copy.clone(), others[0].clone(), others[1].clone()];
    expected.sort();
    assert_eq!(keys(&bucket), expected);
    assert_eq!(bucket.0.lock().unwrap().objects[&copy], encrypted);

    // A refused key is a failure that is counted.
    bucket.0.lock().unwrap().access_key = "changed".into();
    let server = server.restart(settings(true)).await;
    metric(&server, "shelfphonic_backup_failures_total ").await;
}

async fn metric(server: &Server, name: &str) {
    for _ in 0..200 {
        let reply = server.app(Method::GET, "/metrics", "backup-bucket-tests", None).await;
        let text = String::from_utf8(reply.bytes).unwrap();
        if text.lines().any(|l| l.starts_with(name) && !l.ends_with(" 0")) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the backup worker did not report {name}");
}

async fn uploaded(server: &Server) {
    metric(server, "shelfphonic_backup_upload_last_success_timestamp_seconds ").await;
}

#[tokio::test]
async fn a_book_in_a_bucket_downloads_whole_or_not_at_all() {
    let (bucket, endpoint) = Bucket::start().await;
    for n in 1..=2 {
        bucket.put(&format!("audio/Ann/Tides/0{n}.mp3"), |p| audio(p, 2, &[("album", "Tides")]));
    }
    let server = server().await;
    server.post("/libraries", json!({ "name": "Remote", "s3": settings(&endpoint) })).await.ok();
    scanned(&server).await;
    let work = server.only_work().await;
    let path = format!("/editions/{}/download", work["editions"][0]["id"].as_str().unwrap());

    let found = crate::library::unzipped(&server.get(&path).await.bytes);
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].1, bucket.0.lock().unwrap().objects["audio/Ann/Tides/02.mp3"]);

    // The second file can't be fetched once the first has gone out: the download breaks off.
    bucket.0.lock().unwrap().withheld.push("audio/Ann/Tides/02.mp3".into());
    let request = axum::http::Request::get(format!("/api/v1{path}"))
        .header("authorization", format!("Bearer {}", server.admin))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = tower::ServiceExt::oneshot(server.router.clone(), request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.is_err());
}
