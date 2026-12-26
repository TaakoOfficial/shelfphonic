use shelfphonic_server::db;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::{PASSWORD, Server, audio as sound, png};

#[derive(Clone)]
struct Page {
    status: u16,
    kind: &'static str,
    body: Vec<u8>,
    location: Option<String>,
}

/// A podcast host of our own, on this machine.
#[derive(Clone, Default)]
pub(super) struct Host {
    pages: Arc<Mutex<HashMap<String, Page>>>,
    asked: Arc<Mutex<Vec<String>>>,
    address: String,
}

impl Host {
    pub(super) async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = Host { address: format!("http://{}", listener.local_addr().unwrap()), ..Host::default() };
        let router = Router::new().fallback(answer).with_state(host.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        host
    }

    pub(super) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.address)
    }

    pub(super) fn put(&self, path: &str, kind: &'static str, body: impl Into<Vec<u8>>) {
        let page = Page { status: 200, kind, body: body.into(), location: None };
        self.pages.lock().unwrap().insert(path.into(), page);
    }

    fn redirect(&self, path: &str, to: &str) {
        let page = Page { status: 302, kind: "text/plain", body: vec![], location: Some(to.into()) };
        self.pages.lock().unwrap().insert(path.into(), page);
    }

    fn times_asked(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| *p == path).count()
    }

    /// A feed with these episodes, each given as (name, day of June 2025).
    pub(super) fn feed(&self, path: &str, episodes: &[(&str, u32)]) {
        let items: String = episodes
            .iter()
            .map(|(name, day)| {
                format!(
                    "<item><title>Episode {name}</title><guid>{name}</guid>\
                     <pubDate>{day} Jun 2025 10:00:00 GMT</pubDate>\
                     <itunes:duration>100</itunes:duration>\
                     <description><![CDATA[<p>About {name}<script>steal()</script></p>\
                     <img src=\"http://tracker.invalid/x\"><a href=\"javascript:x()\">bad</a> \
                     <a href=\"https://example.com/{name}\">link</a>]]></description>\
                     <enclosure url=\"{}\" type=\"audio/mpeg\" length=\"10\"/></item>",
                    self.url(&format!("/{name}.mp3?token=secret"))
                )
            })
            .collect();
        let feed = format!(
            "<?xml version=\"1.0\"?><rss version=\"2.0\" xmlns:itunes=\"i\"><channel>\
             <title>The Show</title><itunes:author>Ann Host</itunes:author>\
             <description>A show.</description><itunes:image href=\"{}\"/>{items}</channel></rss>",
            self.url("/art.png")
        );
        self.put(path, "application/rss+xml", feed);
        self.put("/art.png", "image/png", png(300, 300));
        for (name, _) in episodes {
            self.put(&format!("/{name}.mp3"), "text/plain-not-really", audio(name));
        }
    }
}

/// Ten bytes that say which episode they are.
fn audio(name: &str) -> Vec<u8> {
    format!("{name:-<10}").into_bytes()
}

async fn answer(State(host): State<Host>, uri: Uri, headers: HeaderMap) -> Response {
    host.asked.lock().unwrap().push(uri.path().to_owned());
    let Some(page) = host.pages.lock().unwrap().get(uri.path()).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(location) = page.location {
        return (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
    }
    let status = StatusCode::from_u16(page.status).unwrap();
    let asked = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        // Some hosts send the whole file whatever is asked.
        .filter(|_| !uri.path().starts_with("/plain/"));
    if let Some((start, end)) = asked {
        let size = page.body.len();
        let start: usize = start.parse().unwrap_or(0);
        let end: usize = end.parse().map_or(size, |last: usize| last + 1).min(size);
        let range = format!("bytes {start}-{}/{size}", end - 1);
        let body = page.body[start..end].to_vec();
        let headers = [(header::CONTENT_TYPE, page.kind.to_owned()), (header::CONTENT_RANGE, range)];
        return (StatusCode::PARTIAL_CONTENT, headers, body).into_response();
    }
    (status, [(header::CONTENT_TYPE, page.kind)], page.body).into_response()
}

pub(super) async fn server_with(change: impl FnOnce(&mut shelfphonic_server::config::Config)) -> Server {
    let mut server = Server::fresh(|config| {
        config.podcast_allow = vec!["127.0.0.1".into()];
        change(config);
    })
    .await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    server
}

pub(super) async fn subscribe(server: &Server, url: &str, options: Value) -> String {
    let mut body = json!({ "feed_url": url });
    for (key, value) in options.as_object().unwrap() {
        body[key] = value.clone();
    }
    server.post("/podcasts", body).await.ok()["id"].as_str().unwrap().to_owned()
}

pub(super) async fn episodes(server: &Server, podcast: &str) -> Vec<Value> {
    server.get(&format!("/podcasts/{podcast}")).await.ok()["episodes"].as_array().unwrap().clone()
}

pub(super) async fn wait_for_download(server: &Server, episode: &str, state: &str) -> Value {
    for _ in 0..600 {
        let found = server.get(&format!("/episodes/{episode}")).await.ok();
        if found["episode"]["download"] == state {
            return found["episode"].clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the episode never became {state}: {}", server.get(&format!("/episodes/{episode}")).await.ok());
}

async fn play(server: &Server, episode: &str, token: &str, range: Option<&str>) -> super::support::Reply {
    let mut request = Request::builder()
        .uri(format!("/api/v1/episodes/{episode}/stream"))
        .header("authorization", format!("Bearer {token}"));
    if let Some(range) = range {
        request = request.header("range", range);
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

fn files(server: &Server) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(podcasts) = std::fs::read_dir(server.data().join("podcasts")) else { return found };
    for podcast in podcasts.flatten() {
        for file in std::fs::read_dir(podcast.path()).unwrap().flatten() {
            found.push(file.file_name().to_string_lossy().into_owned());
        }
    }
    found
}

#[tokio::test]
async fn subscribes_and_shows_safe_notes_to_everyone_and_addresses_only_to_managers() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1), ("two", 2)]);
    let server = server_with(|_| {}).await;
    let reader = server.user("reader", &[], false).await;

    let add = json!({ "feed_url": host.url("/feed?key=secret") });
    server.send(Method::POST, "/podcasts", &reader, Some(add.clone())).await.fails(403, "forbidden");
    let added = server.post("/podcasts", add.clone()).await.ok();
    assert_eq!((&added["title"], &added["author"]), (&json!("The Show"), &json!("Ann Host")));
    assert_eq!(added["episode_count"], 2);
    server.post("/podcasts", add).await.fails(409, "already_subscribed");
    let id = added["id"].as_str().unwrap();

    let art = server.get(&format!("/podcasts/{id}/cover")).await;
    assert_eq!(art.status, 200);
    assert_eq!(art.headers["content-type"], "image/jpeg");

    let seen = server.send(Method::GET, &format!("/podcasts/{id}"), &reader, None).await.ok();
    assert_eq!(seen["feed_url"], Value::Null);
    assert_eq!(seen["episodes"][0]["title"], "Episode two");
    // No address of a file leaves the server, as it may hold a secret.
    assert!(!seen.to_string().contains("secret"), "{seen}");
    let episode = seen["episodes"][0]["id"].as_str().unwrap();
    let detail = server.send(Method::GET, &format!("/episodes/{episode}"), &reader, None).await.ok();
    let notes = detail["notes"].to_string();
    assert!(notes.contains("About two") && notes.contains("https://example.com/two"), "{notes}");
    for hostile in ["steal", "tracker", "javascript", "<"] {
        assert!(!notes.contains(hostile), "{hostile} in {notes}");
    }
    assert_eq!(server.get(&format!("/podcasts/{id}")).await.ok()["feed_url"], host.url("/feed?key=secret"));

    // A permitted person may manage them too.
    let people = server.get("/users").await.ok();
    let account = people.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap().clone();
    let account = account["id"].as_str().unwrap();
    server.patch(&format!("/users/{account}"), json!({ "can_manage_podcasts": true })).await.ok();
    let opml = server.send(Method::GET, "/podcasts/opml", &reader, None).await;
    assert_eq!(opml.status, 200);
    server.send(Method::DELETE, &format!("/podcasts/{id}"), &reader, None).await;
    assert_eq!(server.get("/podcasts").await.ok(), json!([]));
    server.get(&format!("/episodes/{episode}")).await.fails(404, "episode_not_found");
}

#[tokio::test]
async fn plays_through_the_server_and_from_its_own_copy() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1)]);
    // The file is reached through a redirect, as most are.
    host.redirect("/one.mp3", "/cdn/one.mp3");
    host.put("/cdn/one.mp3", "application/x-anything", audio("one"));
    let server = server_with(|_| {}).await;
    let reader = server.user("reader", &[], false).await;
    let id = subscribe(&server, &host.url("/feed"), json!({})).await;
    let episode = episodes(&server, &id).await[0]["id"].as_str().unwrap().to_owned();

    let whole = play(&server, &episode, &reader, None).await;
    assert_eq!((whole.status.as_u16(), whole.bytes.as_slice()), (200, audio("one").as_slice()));
    // Our word for what it is, never the other server's.
    assert_eq!(whole.headers["content-type"], "audio/mpeg");
    assert!(whole.headers["content-security-policy"].to_str().unwrap().contains("sandbox"));
    let part = play(&server, &episode, &reader, Some("bytes=1-3")).await;
    assert_eq!((part.status.as_u16(), part.bytes.as_slice()), (206, b"ne-".as_slice()));
    assert_eq!(part.headers["content-range"], "bytes 1-3/10");
    assert_eq!(play(&server, &episode, "", None).await.status, 401);

    let download = format!("/episodes/{episode}/download");
    server.send(Method::POST, &download, &reader, None).await.fails(403, "forbidden");
    assert_eq!(server.send(Method::POST, &download, &server.admin, None).await.status, 202);
    let kept = wait_for_download(&server, &episode, "done").await;
    assert_eq!(kept["size"], 10);
    assert_eq!(files(&server), [format!("{episode}.mp3")]);
    let asked = host.times_asked("/cdn/one.mp3");
    let part = play(&server, &episode, &reader, Some("bytes=0-2")).await;
    assert_eq!((part.status.as_u16(), part.bytes.as_slice()), (206, b"one".as_slice()));
    assert_eq!(part.headers["content-type"], "audio/mpeg");
    assert_eq!(host.times_asked("/cdn/one.mp3"), asked, "the copy is used");

    server.send(Method::DELETE, &download, &reader, None).await.fails(403, "forbidden");
    assert_eq!(server.delete(&download).await.status, 204);
    assert!(files(&server).is_empty());
}

#[tokio::test]
async fn downloads_stay_within_their_limits_and_retention() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1), ("two", 2)]);
    let server = server_with(|config| config.podcast_max_episode_mb = 1).await;
    let id = subscribe(&server, &host.url("/feed"), json!({ "auto_download": true, "keep": 2 })).await;
    let list = episodes(&server, &id).await;
    let of = |list: &[Value], name: &str| {
        let found = list.iter().find(|e| e["title"] == format!("Episode {name}")).unwrap();
        found["id"].as_str().unwrap().to_owned()
    };
    // Subscribing downloads the newest, not the whole back catalogue.
    wait_for_download(&server, &of(&list, "two"), "done").await;
    assert_eq!(files(&server).len(), 1);

    host.feed("/feed", &[("one", 1), ("two", 2), ("three", 3), ("four", 4)]);
    assert_eq!(
        server.send(Method::POST, &format!("/podcasts/{id}/refresh"), &server.admin, None).await.status,
        204
    );
    let list = episodes(&server, &id).await;
    wait_for_download(&server, &of(&list, "four"), "done").await;
    wait_for_download(&server, &of(&list, "three"), "done").await;
    // Two are kept: the oldest automatic one is gone.
    wait_for_download(&server, &of(&list, "two"), "none").await;
    assert_eq!(files(&server).len(), 2);

    // One a person asked for is not the setting's to remove.
    let one = of(&list, "one");
    server.send(Method::POST, &format!("/episodes/{one}/download"), &server.admin, None).await;
    wait_for_download(&server, &one, "done").await;
    server.patch(&format!("/podcasts/{id}"), json!({ "keep": 1 })).await;
    wait_for_download(&server, &of(&list, "three"), "none").await;
    wait_for_download(&server, &one, "done").await;

    host.put("/two.mp3", "audio/mpeg", vec![0; 2 * 1024 * 1024]);
    let two = of(&list, "two");
    server.send(Method::POST, &format!("/episodes/{two}/download"), &server.admin, None).await;
    let failed = wait_for_download(&server, &two, "failed").await;
    assert!(failed["download_error"].as_str().unwrap().contains("larger than 1 MB"), "{failed}");
    host.put("/two.mp3", "text/html", "<h1>Gone</h1>");
    server.send(Method::POST, &format!("/episodes/{two}/download"), &server.admin, None).await;
    for _ in 0..600 {
        let found = server.get(&format!("/episodes/{two}")).await.ok();
        if found["episode"]["download_error"].as_str().is_some_and(|e| e.contains("web page")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    play(&server, &two, &server.admin, None).await.fails(502, "feed_unavailable");
    assert!(files(&server).iter().all(|f| !f.ends_with(".part")), "{:?}", files(&server));
    server.patch(&format!("/podcasts/{id}"), json!({ "keep": 101 })).await.fails(422, "invalid_keep");
}

#[tokio::test]
async fn places_played_state_and_history_follow_the_audiobook_rules() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1), ("two", 2)]);
    let server = server_with(|_| {}).await;
    let reader = server.user("reader", &[], false).await;
    let id = subscribe(&server, &host.url("/feed"), json!({})).await;
    let list = episodes(&server, &id).await;
    let (two, one) = (list[0]["id"].as_str().unwrap(), list[1]["id"].as_str().unwrap());
    let path = format!("/episodes/{one}/progress");
    let report = |body: Value| server.send(Method::PUT, &path, &reader, Some(body));

    assert_eq!(server.send(Method::GET, &path, &reader, None).await.ok(), Value::Null);
    let saved = report(json!({ "position_ms": 40_000 })).await.ok();
    assert_eq!((&saved["position_ms"], &saved["finished"]), (&json!(40_000), &json!(false)));
    // Something heard earlier does not replace it.
    let kept = report(json!({ "position_ms": 90_000, "age_ms": 60_000 })).await.ok();
    assert_eq!(kept["position_ms"], 40_000);
    // The feed says 100 seconds, so the last two count as the end.
    assert_eq!(report(json!({ "position_ms": 99_000 })).await.ok()["finished"], true);
    // The player measured more: not the end after all, whatever the feed said.
    let measured = report(json!({ "position_ms": 99_000, "duration_ms": 500_000 })).await.ok();
    assert_eq!((&measured["finished"], &measured["position_ms"]), (&json!(false), &json!(99_000)));
    report(json!({ "position_ms": -1 })).await.fails(422, "invalid_progress");

    // Each person their own.
    server.put(&format!("/episodes/{two}/progress"), json!({ "position_ms": 5_000 })).await.ok();
    let started = server.send(Method::GET, "/podcasts/continue", &reader, None).await.ok();
    assert_eq!(started.as_array().unwrap().len(), 1);
    assert_eq!(started[0]["episode"]["id"], one);
    assert_eq!(
        (&started[0]["podcast_title"], &started[0]["episode"]["duration_ms"]),
        (&json!("The Show"), &json!(500_000))
    );
    report(json!({ "position_ms": 500_000, "finished": true })).await.ok();
    assert_eq!(server.send(Method::GET, "/podcasts/continue", &reader, None).await.ok(), json!([]));
    assert_eq!(server.send(Method::DELETE, &path, &reader, None).await.status, 204);
    assert_eq!(server.send(Method::GET, &path, &reader, None).await.ok(), Value::Null);

    let session = "/podcast-listening/4f9f0a0e-2f0e-4c11-9a5e-000000000002";
    for listened in [2000, 5000] {
        let body = json!({ "episode_id": one, "day": "2026-05-04", "start_ms": 0, "position_ms": listened,
                           "listened_ms": listened, "began_age_ms": 60_000, "age_ms": 0 });
        assert_eq!(server.send(Method::PUT, session, &reader, Some(body)).await.status, 204);
    }
    let history = server.send(Method::GET, "/listening", &reader, None).await.ok();
    assert_eq!(history["days"], json!([{ "day": "2026-05-04", "listened_ms": 5000 }]));
    let [entry] = history["sessions"].as_array().unwrap().as_slice() else { panic!("{history}") };
    assert_eq!((&entry["work"], &entry["episode"]["title"]), (&Value::Null, &json!("Episode one")));
    assert_eq!(server.get("/listening").await.ok()["sessions"], json!([]));

    let gone = json!({ "episode_id": "nothing", "day": "2026-05-04", "start_ms": 0, "position_ms": 0,
                       "listened_ms": 1, "began_age_ms": 0, "age_ms": 0 });
    server.send(Method::PUT, session, &reader, Some(gone)).await.fails(404, "episode_not_found");
}

#[tokio::test]
async fn never_goes_where_a_feed_may_not_send_it() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1)]);
    // By default only public addresses are reached.
    let strict = Server::new().await;
    strict
        .post("/podcasts", json!({ "feed_url": host.url("/feed") }))
        .await
        .fails(422, "address_not_allowed");
    let named = host.url("/feed").replace("127.0.0.1", "localhost");
    strict.post("/podcasts", json!({ "feed_url": named })).await.fails(422, "feed_unreadable");
    assert_eq!(host.times_asked("/feed"), 0);

    let server = server_with(|_| {}).await;
    for bad in ["file:///etc/passwd", "ftp://example.com/feed", "http://me:pw@example.com/feed", "nonsense"] {
        server.post("/podcasts", json!({ "feed_url": bad })).await.fails(422, "invalid_feed_address");
    }
    for away in ["http://169.254.169.254/latest/meta-data/", "http://127.0.0.2/feed", "file:///etc/passwd"] {
        host.redirect("/away", away);
        server
            .post("/podcasts", json!({ "feed_url": host.url("/away") }))
            .await
            .fails(422, "feed_unreadable");
    }
    host.put("/page", "text/html", "<html><body>Hello</body></html>");
    server.post("/podcasts", json!({ "feed_url": host.url("/page") })).await.fails(422, "feed_unreadable");
    assert_eq!(server.get("/podcasts").await.ok(), json!([]));

    // Nor may an episode's file lead away.
    host.redirect("/one.mp3", "http://169.254.169.254/latest/meta-data/");
    let id = subscribe(&server, &host.url("/feed"), json!({ "auto_download": true })).await;
    let episode = episodes(&server, &id).await[0]["id"].as_str().unwrap().to_owned();
    let failed = wait_for_download(&server, &episode, "failed").await;
    assert!(failed["download_error"].as_str().unwrap().contains("may not be connected to"), "{failed}");
    play(&server, &episode, &server.admin, None).await.fails(502, "feed_unavailable");

    // A feed that stops working keeps what it had and says why.
    host.put("/feed", "text/html", "<h1>Down</h1>");
    server
        .send(Method::POST, &format!("/podcasts/{id}/refresh"), &server.admin, None)
        .await
        .fails(422, "feed_unreadable");
    let after = server.get(&format!("/podcasts/{id}")).await.ok();
    assert!(after["podcast"]["last_error"].as_str().unwrap().contains("podcast feed"), "{after}");
    assert_eq!(after["episodes"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn opml_goes_out_and_comes_back_and_feeds_are_read_on_their_own() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1)]);
    let server = server_with(|_| {}).await;
    let opml = format!(
        "<opml version=\"2.0\"><body><outline text=\"Mine\" xmlUrl=\"{}\"/>\
         <outline xmlUrl=\"http://10.0.0.1/feed\"/></body></opml>",
        host.url("/feed?a=1&amp;b=2")
    );
    let done = server.post("/podcasts/opml", json!({ "opml": opml })).await.ok();
    assert_eq!(done, json!({ "added": 1, "already": 0, "refused": 1 }));
    let done = server.post("/podcasts/opml", json!({ "opml": opml })).await.ok();
    assert_eq!((&done["added"], &done["already"]), (&json!(0), &json!(1)));
    server.post("/podcasts/opml", json!({ "opml": "<html/>" })).await.fails(422, "not_opml");

    // The scheduled reader fills in what the list did not say.
    for _ in 0..600 {
        if server.get("/podcasts").await.ok()[0]["episode_count"] == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(server.get("/podcasts").await.ok()[0]["title"], "The Show");
    let out = server.get("/podcasts/opml").await;
    assert_eq!(out.headers["content-type"], "text/x-opml; charset=utf-8");
    let out = String::from_utf8(out.bytes).unwrap();
    assert!(out.contains("The Show") && out.contains("/feed?a=1&amp;b=2"), "{out}");
    let reader = server.user("reader", &[], false).await;
    server.send(Method::GET, "/podcasts/opml", &reader, None).await.fails(403, "forbidden");
}

#[tokio::test]
async fn a_download_cut_off_by_a_restart_starts_again() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1)]);
    let server = server_with(|_| {}).await;
    let id = subscribe(&server, &host.url("/feed"), json!({})).await;
    let episode = episodes(&server, &id).await[0]["id"].as_str().unwrap().to_owned();
    // As the database and the disk are left when the server dies partway.
    db::query("UPDATE episodes SET download = 'downloading'").execute(&server.inner.db.write).await.unwrap();
    let folder = server.data().join("podcasts").join(&id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{episode}.part")), "half").unwrap();

    let server = server.restart(|config| config.podcast_allow = vec!["127.0.0.1".into()]).await;
    wait_for_download(&server, &episode, "done").await;
    assert_eq!(files(&server), [format!("{episode}.mp3")]);
}

/// Twenty-five seconds of real audio, as a publisher would serve it.
fn episode_audio() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("episode.mp3");
    sound(&path, 25, &[]);
    std::fs::read(path).unwrap()
}

/// One episode whose file is at `path` on the host, not downloaded.
async fn not_downloaded(host: &Host, server: &Server, path: &str) -> (String, String) {
    host.feed("/feed", &[("one", 1)]);
    host.redirect("/one.mp3", path);
    let podcast = subscribe(server, &host.url("/feed"), json!({})).await;
    let episode = episodes(server, &podcast).await[0]["id"].as_str().unwrap().to_owned();
    (podcast, episode)
}

fn seconds_listed(playlist: &[u8]) -> f64 {
    let text = std::str::from_utf8(playlist).unwrap();
    text.lines().filter_map(|l| l.strip_prefix("#EXTINF:")?.trim_end_matches(',').parse::<f64>().ok()).sum()
}

#[tokio::test]
async fn converts_an_episode_that_was_never_downloaded() {
    let host = Host::start().await;
    host.put("/cdn/one.mp3", "audio/mpeg", episode_audio());
    let server = server_with(|_| {}).await;
    let (podcast, episode) = not_downloaded(&host, &server, "/cdn/one.mp3").await;
    let reader = server.user("reader", &[], false).await;

    let whole = server.send(Method::GET, &format!("/episodes/{episode}/converted"), &reader, None).await;
    assert_eq!(whole.status, StatusCode::OK, "{}", String::from_utf8_lossy(&whole.bytes));
    assert_eq!(whole.headers["content-type"], "audio/mpeg");
    // Twenty-five seconds at 96 kbit/s, and about five from second twenty.
    assert!((270_000..330_000).contains(&whole.bytes.len()), "{}", whole.bytes.len());
    let rest = server
        .send(Method::GET, &format!("/episodes/{episode}/converted?start_ms=20000"), &reader, None)
        .await;
    assert!((40_000..80_000).contains(&rest.bytes.len()), "{}", rest.bytes.len());

    let playlist =
        server.send(Method::GET, &format!("/episodes/{episode}/hls/output.m3u8"), &reader, None).await;
    assert_eq!(playlist.status, StatusCode::OK);
    let listed = seconds_listed(&playlist.bytes);
    assert!((24.0..26.5).contains(&listed), "{listed}");
    let segment = server.send(Method::GET, &format!("/episodes/{episode}/hls/seg-1.ts"), &reader, None).await;
    assert_eq!(segment.status, StatusCode::OK);
    assert_eq!(segment.headers["content-type"], "video/mp2t");
    assert_eq!(segment.bytes.first(), Some(&0x47), "not MPEG-TS");
    assert!(files(&server).is_empty(), "nothing is kept");
    server
        .send(Method::GET, &format!("/episodes/{episode}/converted"), "", None)
        .await
        .fails(401, "unauthorized");

    // An app that asks for converted audio gets it too.
    let play = format!("/api/items/{podcast}/play/{episode}");
    let body = json!({ "forceTranscode": true, "deviceInfo": { "deviceId": "d" } });
    let session = server.app(Method::POST, &play, &reader, Some(body)).await.ok();
    assert_eq!(session["playMethod"], 2, "{session}");
    let address = session["audioTracks"][0]["contentUrl"].as_str().unwrap().to_owned();
    let playlist = server.app(Method::GET, &address, "", None).await;
    assert!((24.0..26.5).contains(&seconds_listed(&playlist.bytes)));
    let segment = address.replace("output.m3u8", "end-2.ts");
    assert_eq!(server.app(Method::GET, &segment, "", None).await.status, StatusCode::OK);
}

#[tokio::test]
async fn converting_from_a_publisher_keeps_the_rules_for_addresses_and_sizes() {
    // Where the feed leads, what the answer is, and what it must say.
    let big = vec![0u8; 1024 * 1024 + 1];
    for (path, kind, body, status, code) in [
        ("/plain/one.mp3", "audio/mpeg", episode_audio(), 422, "cannot_convert"),
        ("/big.mp3", "audio/mpeg", big, 422, "cannot_convert"),
        ("/page.mp3", "text/html", b"<html></html>".to_vec(), 502, "feed_unavailable"),
        ("http://10.0.0.1/one.mp3", "audio/mpeg", Vec::new(), 502, "feed_unavailable"),
        ("http://127.0.0.2/one.mp3", "audio/mpeg", Vec::new(), 502, "feed_unavailable"),
        ("/gone.mp3", "", Vec::new(), 502, "feed_unavailable"),
    ] {
        let host = Host::start().await;
        if !kind.is_empty() {
            host.put(path, kind, body);
        }
        let server = server_with(|config| config.podcast_max_episode_mb = 1).await;
        let (_, episode) = not_downloaded(&host, &server, path).await;
        for address in ["converted", "hls/output.m3u8"] {
            let reply = server.get(&format!("/episodes/{episode}/{address}")).await;
            reply.fails(status, code);
        }
    }
}
