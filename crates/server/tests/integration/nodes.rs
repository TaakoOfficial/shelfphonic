//! Streaming nodes, as they are run: a primary and two nodes, each a process of its own,
//! spoken to over the network. The second node has its own copy of the books, under another
//! path, and is the one that converts.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{Client, Method, Response, StatusCode, header, redirect};
use serde_json::{Value, json};

use crate::support::{Database, PASSWORD, audio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_shelfphonic");
/// Not the primary's address: browsers send cookies by host name, so a node needs its own.
const NODE_HOST: &str = "127.0.0.2";
const MANAGEMENT: &str = "management-token-for-these-tests-only";
const TOKENS: [&str; 2] = ["first-node-token-0123456789abcdefgh", "second-node-token-0123456789abcdefg"];
/// Large enough that no network buffer takes the whole of it.
const LONG_BYTES: usize = 64 * 1024 * 1024;

/// A process that ends with the test.
struct Process {
    child: Child,
    log: PathBuf,
}

impl Process {
    fn start(command: &mut Command, log: PathBuf) -> Self {
        let file = std::fs::File::create(&log).unwrap();
        let child = command.stdout(Stdio::null()).stderr(file).stdin(Stdio::null()).spawn().unwrap();
        Self { child, log }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            let log = std::fs::read_to_string(&self.log).unwrap_or_default();
            eprintln!("--- {} ---\n{log}", self.log.display());
        }
    }
}

fn free_port(host: &str) -> u16 {
    TcpListener::bind((host, 0)).unwrap().local_addr().unwrap().port()
}

/// A command with none of the settings of whoever runs the tests.
fn shelfphonic() -> Command {
    let mut command = Command::new(PROGRAM);
    for (name, _) in std::env::vars() {
        if name.starts_with("SHELFPHONIC_") {
            command.env_remove(name);
        }
    }
    command
}

/// Silence, as a WAV file: large without taking long to make.
fn long_wav(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let data = u32::try_from(LONG_BYTES).unwrap();
    let mut file = std::fs::File::create(path).unwrap();
    let mut header = Vec::new();
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    for part in
        [16u32.to_le_bytes(), [1, 0, 1, 0], 8000u32.to_le_bytes(), 16000u32.to_le_bytes(), [2, 0, 16, 0]]
    {
        header.extend_from_slice(&part);
    }
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data.to_le_bytes());
    file.write_all(&header).unwrap();
    file.write_all(&vec![0; LONG_BYTES]).unwrap();
}

struct Cluster {
    dir: tempfile::TempDir,
    _database: Option<Arc<Database>>,
    primary: Process,
    nodes: [Option<Process>; 2],
    ports: [u16; 2],
    base: String,
    /// Follows nothing, so that a redirect can be looked at.
    client: Client,
    admin: String,
    library: String,
    /// Two short books and a long one.
    short: [String; 2],
    long: String,
}

impl Cluster {
    async fn start(url_seconds: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let media = root.join("media");
        audio(&media.join("Ann/First/1.mp3"), 3, &[("album", "First"), ("artist", "Ann")]);
        audio(&media.join("Ann/Second/1.mp3"), 3, &[("album", "Second"), ("artist", "Ann")]);
        long_wav(&media.join("Bo/Third/1.wav"));
        // The second node's copy, as a machine that doesn't share the disk would have.
        for file in ["Ann/First/1.mp3", "Ann/Second/1.mp3", "Bo/Third/1.wav"] {
            let to = root.join("copy").join(file);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(media.join(file), to).unwrap();
        }

        let database = Database::create().await;
        let port = free_port("127.0.0.1");
        let ports = [free_port(NODE_HOST), free_port(NODE_HOST)];
        let list: Vec<Value> = ["one", "two"]
            .iter()
            .zip(ports)
            .zip(TOKENS)
            .map(|((name, port), token)| {
                json!({ "name": name, "url": format!("http://{NODE_HOST}:{port}"), "token": token })
            })
            .collect();
        std::fs::write(root.join("nodes.json"), Value::from(list).to_string()).unwrap();

        let mut command = shelfphonic();
        command
            .env("SHELFPHONIC_DATA_DIR", root.join("data"))
            .env("SHELFPHONIC_LISTEN", format!("127.0.0.1:{port}"))
            .env("SHELFPHONIC_NODES", root.join("nodes.json"))
            .env("SHELFPHONIC_NODE_URL_SECONDS", url_seconds.to_string())
            .env("SHELFPHONIC_MANAGEMENT_TOKEN", MANAGEMENT)
            .env("SHELFPHONIC_WATCH_DELAY", "0");
        if let Some(database) = &database {
            command.env("SHELFPHONIC_DATABASE_URL", &database.url);
        }
        let primary = Process::start(&mut command, root.join("primary.log"));
        let client = Client::builder().redirect(redirect::Policy::none()).build().unwrap();
        let mut cluster = Self {
            dir,
            _database: database,
            primary,
            nodes: [None, None],
            ports,
            base: format!("http://127.0.0.1:{port}"),
            client,
            admin: String::new(),
            library: String::new(),
            short: Default::default(),
            long: String::new(),
        };
        cluster.ready(&format!("{}/health/ready", cluster.base)).await;
        cluster.set_up(&media).await;
        cluster.start_node(0).await;
        cluster.start_node(1).await;
        cluster.wait_for_nodes([true, true]).await;
        cluster
    }

    fn root(&self) -> PathBuf {
        dunce::canonicalize(self.dir.path()).unwrap()
    }

    async fn start_node(&mut self, at: usize) {
        let root = self.root();
        let media = root.join("media");
        let mapping = match at {
            0 => media.display().to_string(),
            _ => format!("{}={}", media.display(), root.join("copy").display()),
        };
        let mut command = shelfphonic();
        command
            .arg("node")
            .env("SHELFPHONIC_DATA_DIR", root.join(format!("node-{at}")))
            .env("SHELFPHONIC_LISTEN", format!("{NODE_HOST}:{}", self.ports[at]))
            .env("SHELFPHONIC_PRIMARY_URL", &self.base)
            .env("SHELFPHONIC_NODE_TOKEN", TOKENS[at])
            .env("SHELFPHONIC_NODE_MEDIA", mapping)
            .env("SHELFPHONIC_NODE_TRANSCODES", if at == 1 { "2" } else { "0" });
        self.nodes[at] = Some(Process::start(&mut command, root.join(format!("node-{at}.log"))));
        self.ready(&format!("http://{NODE_HOST}:{}/health/ready", self.ports[at])).await;
    }

    async fn ready(&self, url: &str) {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if self.client.get(url).send().await.is_ok_and(|r| r.status().is_success()) {
                return;
            }
            assert!(Instant::now() < until, "{url} never answered");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn send(&self, method: Method, path: &str, token: &str, body: Option<Value>) -> Response {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send().await.unwrap()
    }

    #[track_caller]
    fn api<'a>(
        &'a self,
        method: Method,
        path: &'a str,
        body: Option<Value>,
    ) -> impl Future<Output = Value> + 'a {
        let caller = std::panic::Location::caller();
        async move {
            let token = &self.admin;
            let response = self.send(method, &format!("/api/v1{path}"), token, body).await;
            let status = response.status();
            let text = response.text().await.unwrap();
            assert!(status.is_success(), "{caller}: {status} {text}");
            serde_json::from_str(&text).unwrap_or(Value::Null)
        }
    }

    async fn login(&self, name: &str) -> String {
        let body = json!({ "username": name, "password": PASSWORD, "token_delivery": "body" });
        let response = self.send(Method::POST, "/api/v1/auth/login", "", Some(body)).await;
        response.json::<Value>().await.unwrap()["access_token"].as_str().unwrap().to_owned()
    }

    async fn set_up(&mut self, media: &Path) {
        let body = json!({ "username": "admin", "password": PASSWORD });
        let response = self.send(Method::POST, "/api/v1/setup", "", Some(body)).await;
        assert_eq!(response.status(), StatusCode::OK);
        self.admin = self.login("admin").await;
        let library = json!({ "name": "Books", "paths": [media] });
        self.library =
            self.api(Method::POST, "/libraries", Some(library)).await["id"].as_str().unwrap().into();
        let job = self.api(Method::GET, "/jobs", None).await[0]["id"].as_str().unwrap().to_owned();
        for _ in 0..1200 {
            let state = self.api(Method::GET, &format!("/jobs/{job}"), None).await["state"].clone();
            if state != "queued" && state != "running" {
                assert_eq!(state, "completed");
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let works = self.api(Method::GET, "/works?sort=title", None).await;
        let mut files = Vec::new();
        for work in works["items"].as_array().unwrap() {
            let work = self.api(Method::GET, &format!("/works/{}", work["id"].as_str().unwrap()), None).await;
            files.push(work["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned());
        }
        let [first, second, long] = <[String; 3]>::try_from(files).unwrap();
        (self.short, self.long) = ([first, second], long);
    }

    async fn status(&self) -> Vec<Value> {
        self.api(Method::GET, "/dashboard", None).await["nodes"].as_array().unwrap().clone()
    }

    async fn wait_for_nodes(&self, healthy: [bool; 2]) {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let nodes = self.status().await;
            if nodes.iter().zip(healthy).all(|(node, wanted)| node["healthy"] == wanted) {
                return;
            }
            assert!(Instant::now() < until, "{nodes:#?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn wait_until_idle(&self) {
        let until = Instant::now() + Duration::from_secs(30);
        while self.status().await.iter().any(|node| node["transfers"] != 0) {
            assert!(Instant::now() < until, "a transfer never ended");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Asks for audio as a browser's player does: with the cookie and no other credential.
    async fn play(&self, token: &str, path: &str, range: Option<&str>) -> Response {
        let mut request = self
            .client
            .get(format!("{}{path}", self.base))
            .header(header::COOKIE, format!("shelfphonic_access={token}"));
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        request.send().await.unwrap()
    }

    /// Plays a file and returns the address the primary sends the player to.
    async fn redirect(&self, token: &str, file: &str) -> String {
        let response = self.play(token, &format!("/api/v1/files/{file}/stream"), None).await;
        location(response).await
    }

    async fn follow(&self, address: &str) -> Response {
        self.client.get(address).send().await.unwrap()
    }

    /// Which node an address is at, from 0.
    fn node_of(&self, address: &str) -> usize {
        self.ports
            .iter()
            .position(|port| address.starts_with(&format!("http://{NODE_HOST}:{port}/media/")))
            .unwrap_or_else(|| panic!("not a node: {address}"))
    }

    fn file(&self, relative: &str) -> Vec<u8> {
        std::fs::read(self.root().join("media").join(relative)).unwrap()
    }

    /// The long book, part way through being sent by a node.
    async fn begin(&self, token: &str) -> Response {
        self.wait_until_idle().await;
        let address = self.redirect(token, &self.long).await;
        let mut response = self.follow(&address).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.chunk().await.unwrap().is_some());
        response
    }

    async fn limits(&self, limits: Value) {
        let response = self.send(Method::PUT, "/management/v1/limits", MANAGEMENT, Some(limits)).await;
        assert!(response.status().is_success());
    }

    async fn manage(&self, what: &str) {
        let response =
            self.send(Method::POST, &format!("/management/v1/{what}"), MANAGEMENT, Some(json!({}))).await;
        assert!(response.status().is_success());
    }

    /// An ordinary account that sees the library, and its access token.
    async fn user(&self, name: &str, max_streams: Option<u64>) -> (String, String) {
        let body = json!({ "username": name, "password": PASSWORD, "role": "user", "can_download": false,
                           "can_edit": false, "all_libraries": false, "library_ids": [self.library],
                           "max_streams": max_streams });
        let user = self.api(Method::POST, "/users", Some(body)).await;
        (user["id"].as_str().unwrap().to_owned(), self.login(name).await)
    }
}

async fn location(response: Response) -> String {
    let status = response.status();
    let found = response.headers().get(header::LOCATION).map(|v| v.to_str().unwrap().to_owned());
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT, "{}", response.text().await.unwrap());
    found.unwrap()
}

async fn fails(response: Response, status: u16, code: &str) {
    assert_eq!(response.status().as_u16(), status);
    assert_eq!(response.json::<Value>().await.unwrap()["error"]["code"], code);
}

/// Reads on until the sending stops, and checks that it was cut off and not finished.
async fn assert_cut_off(mut response: Response) {
    let started = Instant::now();
    let mut read = 0;
    let whole = loop {
        match tokio::time::timeout(Duration::from_secs(30), response.chunk()).await {
            Ok(Ok(Some(piece))) => {
                read += piece.len();
                // Slowly, so that the file is still being sent when the word arrives.
                if read < LONG_BYTES / 2 && started.elapsed() < Duration::from_secs(2) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            Ok(Ok(None)) => break true,
            Ok(Err(_)) => break false,
            Err(_) => panic!("neither sent nor cut off"),
        }
    };
    assert!(!whole && read < LONG_BYTES, "{read} bytes arrived");
}

#[tokio::test(flavor = "multi_thread")]
async fn nodes_send_the_audio_and_the_primary_keeps_the_rules_and_the_count() {
    let cluster = Cluster::start(600).await;
    let original = cluster.file("Ann/First/1.mp3");
    let stream = format!("/api/v1/files/{}/stream", cluster.short[0]);

    // Both nodes send the same bytes, one from its own copy, in parts or whole.
    let mut used = [false; 2];
    for _ in 0..4 {
        let address = cluster.redirect(&cluster.admin, &cluster.short[0]).await;
        used[cluster.node_of(&address)] = true;
        let whole = cluster.follow(&address).await;
        assert_eq!(whole.status(), StatusCode::OK);
        assert_eq!(whole.headers()["content-type"], "audio/mpeg");
        assert_eq!(whole.headers()["cache-control"], "private, no-store");
        assert_eq!(whole.headers()["access-control-allow-origin"], "*");
        let etag = whole.headers()["etag"].clone();
        assert_eq!(whole.bytes().await.unwrap(), original.as_slice());
        let part = cluster.client.get(&address).header(header::RANGE, "bytes=10-19");
        let part = part.header(header::IF_RANGE, etag.clone()).send().await.unwrap();
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(part.headers()["content-range"], format!("bytes 10-19/{}", original.len()));
        assert_eq!(part.bytes().await.unwrap(), original[10..20]);
        // The primary gives the same file the same name.
        let own = cluster.play(&cluster.admin, &format!("{stream}?direct=true"), None).await;
        assert_eq!(own.status(), StatusCode::OK);
        assert_eq!(own.headers()["etag"], etag);
    }
    assert_eq!(used, [true, true], "the less used node is chosen");

    // Counted where everything else is counted.
    cluster.wait_until_idle().await;
    let report = cluster.api(Method::GET, "/dashboard", None).await;
    let sent: u64 =
        report["nodes"].as_array().unwrap().iter().map(|n| n["sent_bytes"].as_u64().unwrap()).sum();
    assert_eq!(sent, 4 * (original.len() as u64 + 10));
    assert!(report["bandwidth"]["sent_bytes"].as_u64().unwrap() >= sent);
    let playing = &report["playing"].as_array().unwrap()[0];
    assert_eq!(playing["format"], "mp3");
    assert!(playing["sent_bytes"].as_u64().unwrap() >= sent);

    // A load held on one node sends the next listener to the other.
    let held = cluster.begin(&cluster.admin).await;
    let busy = cluster.status().await.iter().position(|n| n["transfers"] == 1).unwrap();
    let next = cluster.redirect(&cluster.admin, &cluster.short[1]).await;
    assert_ne!(cluster.node_of(&next), busy);
    drop(held);

    // A client that sends a header keeps to the primary, so that no node is ever given it.
    let header_only = cluster.send(Method::GET, &stream, &cluster.admin, None).await;
    assert_eq!(header_only.status(), StatusCode::OK);
    // So do downloads.
    let download = format!("/api/v1/files/{}/content", cluster.short[0]);
    assert_eq!(cluster.play(&cluster.admin, &download, None).await.status(), StatusCode::OK);

    // An app that plays by a session's address is sent on too, and stops when it closes.
    let items = cluster
        .send(
            Method::GET,
            &format!("/api/libraries/{}/items?sort=media.metadata.title", cluster.library),
            &cluster.admin,
            None,
        )
        .await;
    let item = items.json::<Value>().await.unwrap()["results"][0]["id"].as_str().unwrap().to_owned();
    let play = format!("/api/items/{item}/play");
    let session = cluster.send(Method::POST, &play, &cluster.admin, Some(json!({}))).await;
    let session = session.json::<Value>().await.unwrap();
    let track = format!("{}/public/session/{}/track/1", cluster.base, session["id"].as_str().unwrap());
    let address = location(cluster.follow(&track).await).await;
    assert_eq!(cluster.follow(&address).await.status(), StatusCode::OK);
    let close = format!("/api/session/{}/close", session["id"].as_str().unwrap());
    let closed = cluster.send(Method::POST, &close, &cluster.admin, Some(json!({}))).await;
    assert!(closed.status().is_success());
    assert_eq!(cluster.follow(&address).await.status(), StatusCode::NOT_FOUND);

    // Under a bandwidth limit everything goes through the primary's one queue.
    cluster.limits(json!({ "max_bytes_per_second": 50_000_000 })).await;
    assert_eq!(cluster.play(&cluster.admin, &stream, None).await.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn conversions_run_on_a_node_that_offers_them() {
    let cluster = Cluster::start(600).await;
    let converted = format!("/api/v1/files/{}/converted", cluster.short[0]);
    let address = location(cluster.play(&cluster.admin, &converted, None).await).await;
    assert_eq!(cluster.node_of(&address), 1, "the only one that converts");
    let audio = cluster.follow(&address).await;
    assert_eq!(audio.status(), StatusCode::OK);
    assert_eq!(audio.headers()["content-type"], "audio/mpeg");
    assert!(audio.bytes().await.unwrap().len() > 10_000);
    let own = cluster.play(&cluster.admin, &format!("{converted}?direct=true"), None).await;
    assert_eq!(own.status(), StatusCode::OK);

    // An app's segments, asked for one by one.
    let items = cluster
        .send(
            Method::GET,
            &format!("/api/libraries/{}/items?sort=media.metadata.title", cluster.library),
            &cluster.admin,
            None,
        )
        .await;
    let item = items.json::<Value>().await.unwrap()["results"][0]["id"].as_str().unwrap().to_owned();
    let play = format!("/api/items/{item}/play");
    let session =
        cluster.send(Method::POST, &play, &cluster.admin, Some(json!({ "forceTranscode": true }))).await;
    let session = session.json::<Value>().await.unwrap();
    let playlist = format!("{}{}", cluster.base, session["audioTracks"][0]["contentUrl"].as_str().unwrap());
    let listed = cluster.follow(&playlist).await;
    assert_eq!(listed.status(), StatusCode::OK);
    let name = listed.text().await.unwrap().lines().find(|l| l.ends_with(".ts")).unwrap().to_owned();
    let segment = location(cluster.follow(&playlist.replace("output.m3u8", &name)).await).await;
    assert_eq!(cluster.node_of(&segment), 1);
    let segment = cluster.follow(&segment).await;
    assert_eq!(segment.headers()["content-type"], "video/mp2t");
    assert!(segment.bytes().await.unwrap().len() > 10_000);

    // With nothing to convert on, the primary does it itself.
    let mut cluster = cluster;
    cluster.nodes[1] = None;
    cluster.wait_for_nodes([true, false]).await;
    assert_eq!(cluster.play(&cluster.admin, &converted, None).await.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn when_nodes_go_others_or_the_primary_take_over() {
    let mut cluster = Cluster::start(600).await;
    let file = cluster.short[0].clone();
    let original = cluster.file("Ann/First/1.mp3");

    // A node that has just died is still chosen once. The player finds nothing there and
    // asks again, and is sent elsewhere.
    cluster.nodes[0] = None;
    let mut address = cluster.redirect(&cluster.admin, &file).await;
    if cluster.node_of(&address) == 0 {
        assert!(cluster.client.get(&address).send().await.is_err());
        address = cluster.redirect(&cluster.admin, &file).await;
    }
    assert_eq!(cluster.node_of(&address), 1);
    assert_eq!(cluster.follow(&address).await.bytes().await.unwrap(), original.as_slice());

    // Once it has been silent for long enough it is not chosen at all.
    cluster.wait_for_nodes([false, true]).await;
    for _ in 0..3 {
        let address = cluster.redirect(&cluster.admin, &file).await;
        assert_eq!(cluster.node_of(&address), 1);
        assert_eq!(cluster.follow(&address).await.status(), StatusCode::OK);
    }

    // With none left, the primary sends the file.
    cluster.nodes[1] = None;
    cluster.wait_for_nodes([false, false]).await;
    let own = cluster.play(&cluster.admin, &format!("/api/v1/files/{file}/stream"), None).await;
    assert_eq!(own.status(), StatusCode::OK);
    assert_eq!(own.bytes().await.unwrap(), original.as_slice());

    // And a node that comes back is used again.
    cluster.start_node(0).await;
    cluster.wait_for_nodes([true, false]).await;
    let address = cluster.redirect(&cluster.admin, &file).await;
    assert_eq!(cluster.follow(&address).await.status(), StatusCode::OK);

    // A copy that differs from the primary's file is not sent.
    let path = cluster.root().join("media/Ann/Second/1.mp3");
    cluster.start_node(1).await;
    cluster.wait_for_nodes([true, true]).await;
    std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"more").unwrap();
    let second = cluster.short[1].clone();
    let mut answers = Vec::new();
    for _ in 0..4 {
        let address = cluster.redirect(&cluster.admin, &second).await;
        answers.push((cluster.node_of(&address), cluster.follow(&address).await.status()));
    }
    for (node, status) in answers {
        let expected = if node == 0 { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
        assert_eq!(status, expected, "node {node}");
    }

    // A primary that is gone ends what nodes are sending.
    let sending = cluster.begin(&cluster.admin).await;
    cluster.primary.child.kill().unwrap();
    assert_cut_off_after_primary(sending).await;
}

/// As [`assert_cut_off`], reading too slowly to finish before the node gives up.
async fn assert_cut_off_after_primary(mut response: Response) {
    let started = Instant::now();
    let mut read = 0;
    loop {
        match tokio::time::timeout(Duration::from_secs(30), response.chunk()).await {
            Ok(Ok(Some(piece))) => {
                read += piece.len();
                // Ten seconds without the primary is what a node allows.
                if started.elapsed() < Duration::from_secs(14) {
                    let part_of_the_file =
                        Duration::from_secs(14).mul_f64(piece.len() as f64 / LONG_BYTES as f64);
                    tokio::time::sleep(part_of_the_file * 3).await;
                }
            }
            Ok(Ok(None)) => panic!("the whole file arrived: {read} bytes"),
            Ok(Err(_)) => break,
            Err(_) => panic!("neither sent nor cut off"),
        }
    }
    assert!(read < LONG_BYTES);
}

#[tokio::test(flavor = "multi_thread")]
async fn addresses_that_are_changed_run_out_or_replaced_are_refused() {
    let cluster = Cluster::start(5).await;
    let file = cluster.short[0].clone();
    let address = cluster.redirect(&cluster.admin, &file).await;
    let node = cluster.node_of(&address);
    assert_eq!(cluster.follow(&address).await.status(), StatusCode::OK);

    let (start, ticket) = address.rsplit_once('/').unwrap();
    let parts: Vec<&str> = ticket.split('.').collect();
    // Key, node, grant, file, time and signature: none can be changed.
    for at in 1..parts.len() {
        let mut changed = parts.clone();
        let other = match at {
            1 => "9".to_owned(),
            4 => cluster.short[1].clone(),
            5 => "9999999999".to_owned(),
            _ => parts[at].chars().rev().collect(),
        };
        changed[at] = &other;
        let response = cluster.follow(&format!("{start}/{}", changed.join("."))).await;
        fails(response, 403, "bad_address").await;
    }
    fails(cluster.follow(&format!("{start}/nonsense")).await, 403, "bad_address").await;
    // One node's address is nothing to the other.
    let elsewhere = address.replace(&cluster.ports[node].to_string(), &cluster.ports[1 - node].to_string());
    fails(cluster.follow(&elsewhere).await, 403, "bad_address").await;

    // Out of time.
    tokio::time::sleep(Duration::from_secs(6)).await;
    fails(cluster.follow(&address).await, 403, "address_expired").await;

    // Replaced, by an administrator alone. An address made afterwards works at once, though
    // the node may not have heard of the new key yet.
    let before = cluster.redirect(&cluster.admin, &file).await;
    let (_, listener) = cluster.user("listener", None).await;
    let refused = cluster.send(Method::POST, "/api/v1/dashboard/nodes/keys", &listener, None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    cluster.api(Method::POST, "/dashboard/nodes/keys", None).await;
    let after = cluster.redirect(&cluster.admin, &file).await;
    assert_eq!(cluster.follow(&after).await.status(), StatusCode::OK);
    assert!(!cluster.follow(&before).await.status().is_success());

    // The node API takes a node's token and nothing else.
    let beat = json!({ "roots": [], "transcodes": 0, "leaving": false });
    for token in ["", "wrong-token-wrong-token-wrong-token", &cluster.admin] {
        let response = cluster.send(Method::POST, "/node/v1/heartbeat", token, Some(beat.clone())).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    // A node's token is nothing to the rest of the server.
    let response = cluster.send(Method::GET, "/api/v1/works", TOKENS[0], None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn whatever_ends_the_right_to_listen_ends_what_a_node_is_sending() {
    let cluster = Cluster::start(600).await;

    // The sign-in ends.
    let (_, token) = cluster.user("leaver", None).await;
    let sending = cluster.begin(&token).await;
    let out = cluster.send(Method::GET, "/api/v1/auth/sessions", &token, None).await;
    let session = out.json::<Value>().await.unwrap()[0]["id"].as_str().unwrap().to_owned();
    let address = cluster.redirect(&token, &cluster.short[0]).await;
    let end = format!("/api/v1/auth/sessions/{session}");
    assert!(cluster.send(Method::DELETE, &end, &token, None).await.status().is_success());
    assert_cut_off(sending).await;
    // An address made before it ended is no good either.
    fails(cluster.follow(&address).await, 401, "unauthorized").await;

    // The account is turned off.
    let (id, token) = cluster.user("disabled", None).await;
    let sending = cluster.begin(&token).await;
    cluster.api(Method::PATCH, &format!("/users/{id}"), Some(json!({ "is_active": false }))).await;
    assert_cut_off(sending).await;

    // The library is taken away.
    let (id, token) = cluster.user("moved", None).await;
    let sending = cluster.begin(&token).await;
    cluster.api(Method::PATCH, &format!("/users/{id}"), Some(json!({ "library_ids": [] }))).await;
    assert_cut_off(sending).await;

    // The account's one place goes to something else.
    let (_, token) = cluster.user("single", Some(1)).await;
    let sending = cluster.begin(&token).await;
    let second = cluster.short[1].clone();
    let full = cluster.play(&token, &format!("/api/v1/files/{second}/stream"), None).await;
    fails(full, 409, "stream_limit").await;
    let works = cluster.send(Method::GET, "/api/v1/works?sort=title", &token, None).await;
    let long = works.json::<Value>().await.unwrap()["items"][2]["id"].as_str().unwrap().to_owned();
    let work = cluster.send(Method::GET, &format!("/api/v1/works/{long}"), &token, None).await;
    let edition = work.json::<Value>().await.unwrap()["editions"][0]["id"].as_str().unwrap().to_owned();
    let release = format!("/api/v1/streams/{edition}");
    assert!(cluster.send(Method::DELETE, &release, &token, None).await.status().is_success());
    assert_cut_off(sending).await;

    // The server is suspended.
    let sending = cluster.begin(&cluster.admin).await;
    cluster.manage("suspend").await;
    assert_cut_off(sending).await;
    cluster.manage("reactivate").await;

    // The month's transfer is used up.
    cluster.wait_for_nodes([true, true]).await;
    let sending = cluster.begin(&cluster.admin).await;
    cluster.limits(json!({ "monthly_transfer_bytes": 1 })).await;
    assert_cut_off(sending).await;
    let after = cluster.play(&cluster.admin, &format!("/api/v1/files/{second}/stream"), None).await;
    fails(after, 403, "transfer_limit").await;
}
