use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use clap::{Args, FromArgMatches};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use shelfphonic_media::launcher::{RUNNER_ARG, Runner};
use shelfphonic_server::App;
use shelfphonic_server::config::Config;
use shelfphonic_server::db;
use sqlx::Connection;
use tower::ServiceExt;

pub const PASSWORD: &str = "correct horse battery";

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub bytes: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes)
            .unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&self.bytes)))
    }

    #[track_caller]
    pub fn ok(self) -> Value {
        assert_eq!(self.status, StatusCode::OK, "{}", String::from_utf8_lossy(&self.bytes));
        self.json()
    }

    #[track_caller]
    pub fn fails(self, status: u16, code: &str) {
        assert_eq!(self.status.as_u16(), status, "{}", String::from_utf8_lossy(&self.bytes));
        assert_eq!(self.json()["error"]["code"], code);
    }

    /// The apps' routes answer with a sentence rather than an error code.
    #[track_caller]
    pub fn fails_plain(self, status: u16) {
        assert_eq!(self.status.as_u16(), status, "{}", String::from_utf8_lossy(&self.bytes));
    }
}

/// Set to run the tests on PostgreSQL: the address of a server, with a user that may create
/// databases. Unset, they run on SQLite.
const POSTGRES: &str = "SHELFPHONIC_TEST_DATABASE_URL";

/// A PostgreSQL database of its own for one test server, dropped with it.
pub struct Database {
    pub url: String,
    server: String,
    name: String,
}

impl Database {
    /// A new, empty database, or None when the tests run on SQLite.
    pub async fn create() -> Option<Arc<Self>> {
        let server = std::env::var(POSTGRES).ok().filter(|url| !url.is_empty())?;
        let name = format!("test_{}", db::new_id().replace('-', ""));
        on_server(&server, &format!("CREATE DATABASE {name}")).await;
        let mut url = url::Url::parse(&server).unwrap();
        url.set_path(&name);
        Some(Arc::new(Self { url: url.into(), server, name }))
    }
}

async fn on_server(server: &str, statement: &str) {
    let mut connection = sqlx::PgConnection::connect(server).await.expect("the test PostgreSQL server");
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned())).execute(&mut connection).await.unwrap();
    connection.close().await.unwrap();
}

impl Drop for Database {
    fn drop(&mut self) {
        let (server, statement) = (self.server.clone(), format!("DROP DATABASE {} WITH (FORCE)", self.name));
        // On a thread of its own, since this may run inside the test's runtime.
        let dropped = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(on_server(&server, &statement));
        });
        let _ = dropped.join();
    }
}

pub struct Server {
    pub inner: Arc<App>,
    pub router: Router,
    database: Option<Arc<Database>>,
    data: Arc<tempfile::TempDir>,
    media: Arc<tempfile::TempDir>,
    pub admin: String,
}

pub fn config(data: &Path) -> Config {
    let matches = Config::augment_args(clap::Command::new("test")).get_matches_from(["test"]);
    let mut config = Config::from_arg_matches(&matches).unwrap();
    config.data_dir = data.to_owned();
    // Tests ask for their scans, so that nothing else starts one.
    config.watch_delay = 0;
    // As `main` does, so that scans and conversions here run as confined as for real.
    if cfg!(unix) {
        config.tool_runner = Some(Runner::new(env!("CARGO_BIN_EXE_shelfphonic"), [RUNNER_ARG]));
    }
    config
}

impl Server {
    /// A server that nobody has set up yet.
    pub async fn fresh(change: impl FnOnce(&mut Config)) -> Self {
        let data = Arc::new(tempfile::tempdir().unwrap());
        let media = Arc::new(tempfile::tempdir().unwrap());
        Self::open(data, media, Database::create().await, change).await
    }

    /// A server on SQLite, whichever database the tests run on.
    pub async fn on_sqlite() -> Self {
        let data = Arc::new(tempfile::tempdir().unwrap());
        let media = Arc::new(tempfile::tempdir().unwrap());
        Self::open(data, media, None, |_| {}).await.set_up().await
    }

    /// A server over a PostgreSQL database that already holds something.
    pub async fn over(database: Arc<Database>, change: impl FnOnce(&mut Config)) -> Self {
        let data = Arc::new(tempfile::tempdir().unwrap());
        let media = Arc::new(tempfile::tempdir().unwrap());
        Self::open(data, media, Some(database), change).await
    }

    async fn open(
        data: Arc<tempfile::TempDir>,
        media: Arc<tempfile::TempDir>,
        database: Option<Arc<Database>>,
        change: impl FnOnce(&mut Config),
    ) -> Self {
        let mut config = config(data.path());
        config.database_url = database.as_ref().map(|d| d.url.clone());
        change(&mut config);
        let app = App::start(config).await.unwrap();
        Self { router: app.router(), inner: app, data, media, database, admin: String::new() }
    }

    /// The database file, or for PostgreSQL a copy of everything in it, as a backup is made.
    pub async fn database_file(&self) -> Vec<u8> {
        if self.database.is_none() {
            return std::fs::read(self.data().join("shelfphonic.db")).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy.db");
        self.inner.db.backup(&copy).await.unwrap();
        std::fs::read(copy).unwrap()
    }

    /// Everything the database holds as it is stored, to look for what must not be there.
    pub async fn stored(&self) -> Vec<Vec<u8>> {
        let log = std::fs::read(self.data().join("shelfphonic.db-wal")).unwrap_or_default();
        vec![self.database_file().await, log]
    }

    /// A server with an administrator named "admin".
    pub async fn new() -> Self {
        Self::fresh(|_| {}).await.set_up().await
    }

    /// Makes the administrator.
    pub async fn set_up(self) -> Self {
        let mut server = self;
        let body = json!({ "username": "admin", "password": PASSWORD });
        let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
        server.admin = session["access_token"].as_str().unwrap().to_owned();
        server
    }

    /// Stops this server and starts another on the same data, as a restart would.
    pub async fn restart(self, change: impl FnOnce(&mut Config)) -> Self {
        self.inner.jobs.shutdown().await;
        for _ in 0..200 {
            // A suspended server lists nothing, and runs nothing either.
            let listed = self.get("/jobs").await;
            let running = listed.status == StatusCode::OK
                && listed.json().as_array().unwrap().iter().any(|j| j["state"] == "running");
            if !running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let database = self.database.clone();
        let mut next = Self::open(self.data.clone(), self.media.clone(), database, change).await;
        next.admin = self.admin;
        next
    }

    /// Where this server's PostgreSQL database is, if it has one.
    pub fn database_url(&self) -> Option<&str> {
        self.database.as_deref().map(|d| d.url.as_str())
    }

    pub fn data(&self) -> &Path {
        self.data.path()
    }

    pub fn media(&self, relative: &str) -> PathBuf {
        self.media.path().join(relative)
    }

    pub async fn raw(&self, request: Request<Body>) -> Reply {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes().to_vec();
        Reply { status: parts.status, headers: parts.headers, bytes }
    }

    pub async fn send(&self, method: Method, path: &str, token: &str, body: Option<Value>) -> Reply {
        self.app(method, &format!("/api/v1{path}"), token, body).await
    }

    /// A request to any address, as apps make them.
    pub async fn app(&self, method: Method, path: &str, token: &str, body: Option<Value>) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        if !token.is_empty() {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let body = match body {
            Some(json) => {
                request = request.header("content-type", "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        self.raw(request.body(body).unwrap()).await
    }

    pub async fn get(&self, path: &str) -> Reply {
        self.send(Method::GET, path, &self.admin, None).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, &self.admin, Some(body)).await
    }
    pub async fn patch(&self, path: &str, body: Value) -> Reply {
        self.send(Method::PATCH, path, &self.admin, Some(body)).await
    }
    pub async fn put(&self, path: &str, body: Value) -> Reply {
        self.send(Method::PUT, path, &self.admin, Some(body)).await
    }
    pub async fn delete(&self, path: &str) -> Reply {
        self.send(Method::DELETE, path, &self.admin, None).await
    }

    pub async fn login(&self, username: &str, password: &str) -> Reply {
        let body = json!({ "username": username, "password": password, "token_delivery": "body" });
        self.send(Method::POST, "/auth/login", "", Some(body)).await
    }

    /// Creates an ordinary account and returns its access token.
    pub async fn user(&self, name: &str, libraries: &[&str], can_download: bool) -> String {
        self.post(
            "/users",
            json!({ "username": name, "password": PASSWORD, "role": "user", "can_download": can_download,
                    "can_edit": false, "all_libraries": false, "library_ids": libraries }),
        )
        .await
        .ok();
        self.login(name, PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned()
    }

    pub async fn jobs(&self) -> Vec<Value> {
        self.get("/jobs").await.ok().as_array().unwrap().clone()
    }

    pub async fn wait_for_job(&self, id: &str) -> Value {
        for _ in 0..1200 {
            let job = self.get(&format!("/jobs/{id}")).await.ok();
            if !matches!(job["state"].as_str(), Some("queued" | "running")) {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the scan did not finish");
    }

    /// Creates a library over a media subfolder, waits for its first scan, returns its id.
    pub async fn library(&self, name: &str, folder: &str) -> String {
        std::fs::create_dir_all(self.media(folder)).unwrap();
        let body = json!({ "name": name, "paths": [self.media(folder)] });
        let id = self.post("/libraries", body).await.ok()["id"].as_str().unwrap().to_owned();
        let job = self.jobs().await[0].clone();
        assert_eq!(job["library_id"], id.as_str());
        let job = self.wait_for_job(job["id"].as_str().unwrap()).await;
        assert_eq!(job["state"], "completed", "{job}");
        id
    }

    pub async fn scan_with(&self, library: &str, options: Value) -> Value {
        let job = self.post(&format!("/libraries/{library}/scan"), options).await.ok();
        self.wait_for_job(job["id"].as_str().unwrap()).await
    }

    pub async fn scan(&self, library: &str) -> Value {
        self.scan_with(library, json!({})).await
    }

    pub async fn works(&self, query: &str) -> Vec<Value> {
        self.get(&format!("/works?{query}")).await.ok()["items"].as_array().unwrap().clone()
    }

    /// The only work in the server, in full.
    pub async fn only_work(&self) -> Value {
        let works = self.works("").await;
        assert_eq!(works.len(), 1, "{works:#?}");
        self.get(&format!("/works/{}", works[0]["id"].as_str().unwrap())).await.ok()
    }
}

/// Makes a second of real audio with FFmpeg.
pub fn audio(path: &Path, seconds: u32, tags: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut command = std::process::Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"]);
    command.arg(format!("sine=frequency=300:sample_rate=22050:duration={seconds}"));
    for (key, value) in tags {
        command.args(["-metadata", &format!("{key}={value}")]);
    }
    let status = command.args(["-b:a", "32k"]).arg(path).status().expect("these tests need FFmpeg");
    assert!(status.success());
}

/// An M4B with two chapters, embedded artwork and full tags.
pub fn m4b(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let work = tempfile::tempdir().unwrap();
    let meta = work.path().join("meta.txt");
    std::fs::write(
        &meta,
        ";FFMETADATA1\nalbum=The Left Hand of Darkness (Unabridged)\nartist=Ursula K. Le Guin\n\
         composer=George Guidall\ndate=1969\ngenre=Science Fiction\ncomment=<p>Winter.</p>\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=A Parade\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=3000\ntitle=The Place Inside\n",
    )
    .unwrap();
    let art = work.path().join("art.png");
    std::fs::write(&art, png(600, 600)).unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "sine=duration=3", "-i"])
        .arg(&meta)
        .arg("-i")
        .arg(&art)
        .args(["-map", "0:a", "-map", "2:v", "-map_metadata", "1", "-map_chapters", "1"])
        .args(["-c:v", "copy", "-disposition:v", "attached_pic", "-b:a", "32k", "-f", "mp4"])
        .arg(path)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
}

pub fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

pub fn epub(path: &Path, title: &str, author: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    let opf = format!(
        "<package><metadata><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator>\
         <dc:language>en</dc:language><dc:identifier>9780306406157</dc:identifier></metadata>\
         <manifest><item id=\"c\" href=\"c.png\" media-type=\"image/png\" properties=\"cover-image\"/>\
         </manifest></package>"
    );
    let container = "<container><rootfiles><rootfile full-path=\"b.opf\"/></rootfiles></container>";
    for (name, data) in [
        ("META-INF/container.xml", container.as_bytes()),
        ("b.opf", opf.as_bytes()),
        ("c.png", &png(300, 450)),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}
