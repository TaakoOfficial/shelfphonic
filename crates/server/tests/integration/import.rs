use std::io::Write;

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

use crate::support::{Reply, Server, audio};

/// The columns that are read, declared as Audiobookshelf 3.0.1 declares them.
const SCHEMA: &str = "
CREATE TABLE migrationsMeta (key VARCHAR(255), value VARCHAR(255));
CREATE TABLE users (id UUID PRIMARY KEY, username VARCHAR(255), pash VARCHAR(255), type VARCHAR(255),
  isActive TINYINT(1), isLocked TINYINT(1), permissions JSON, bookmarks JSON, createdAt DATETIME);
CREATE TABLE libraries (id UUID PRIMARY KEY, name VARCHAR(255), displayOrder INTEGER, mediaType VARCHAR(255));
CREATE TABLE libraryFolders (id UUID PRIMARY KEY, path VARCHAR(255), libraryId UUID);
CREATE TABLE books (id UUID PRIMARY KEY, title VARCHAR(255), isbn VARCHAR(255), asin VARCHAR(255),
  explicit TINYINT(1), duration FLOAT, audioFiles JSON);
CREATE TABLE authors (id UUID PRIMARY KEY, name VARCHAR(255));
CREATE TABLE bookAuthors (id UUID PRIMARY KEY, bookId UUID, authorId UUID);
CREATE TABLE libraryItems (id UUID PRIMARY KEY, relPath VARCHAR(255), mediaId UUID, mediaType VARCHAR(255),
  libraryId UUID, libraryFolderId UUID);
CREATE TABLE mediaProgresses (id UUID PRIMARY KEY, mediaItemId UUID, mediaItemType VARCHAR(255),
  currentTime FLOAT, isFinished TINYINT(1), ebookProgress FLOAT, finishedAt DATETIME, createdAt DATETIME,
  updatedAt DATETIME, userId UUID);
CREATE TABLE devices (id UUID PRIMARY KEY, deviceId VARCHAR(255), clientName VARCHAR(255),
  clientVersion VARCHAR(255), deviceName VARCHAR(255), deviceVersion VARCHAR(255), extraData JSON);
CREATE TABLE playbackSessions (id UUID PRIMARY KEY, mediaItemId UUID, mediaItemType VARCHAR(255),
  mediaPlayer VARCHAR(255), startTime FLOAT, currentTime FLOAT, timeListening INTEGER, date VARCHAR(255),
  createdAt DATETIME, updatedAt DATETIME, userId UUID, deviceId UUID);
CREATE TABLE collections (id UUID PRIMARY KEY, name VARCHAR(255), description TEXT, createdAt DATETIME);
CREATE TABLE collectionBooks (collectionId UUID, bookId UUID, \"order\" INTEGER);
CREATE TABLE playlists (id UUID PRIMARY KEY, name VARCHAR(255), description TEXT, createdAt DATETIME, userId UUID);
CREATE TABLE playlistMediaItems (playlistId UUID, mediaItemId UUID, mediaItemType VARCHAR(255), \"order\" INTEGER);
INSERT INTO migrationsMeta VALUES ('version', '3.0.1');
INSERT INTO libraries VALUES ('lib', 'Audiobooks', 1, 'book');
INSERT INTO libraryFolders VALUES ('folder', '/audiobooks', 'lib');
INSERT INTO authors VALUES ('author', 'Ann Author');
INSERT INTO devices VALUES ('device', 'd', 'Test App', '1.0', 'Phone', '34', '{\"manufacturer\":\"Acme\"}');
INSERT INTO collections VALUES ('c', 'Favourites', NULL, NULL);
";

const OPEN: &str = r#"{"download":true,"accessAllLibraries":true,"accessAllTags":true}"#;

fn backup_of(database: &[u8]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    zip.start_file("absdatabase.sqlite", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(database).unwrap();
    zip.finish().unwrap();
    out.into_inner()
}

/// A backup with the given rows added.
async fn backup(rows: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("absdatabase.sqlite");
    let options = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{SCHEMA}{rows}"))).execute(&pool).await.unwrap();
    pool.close().await;
    backup_of(&std::fs::read(&path).unwrap())
}

fn user(id: &str, name: &str, password: &str, permissions: &str, bookmarks: &str) -> String {
    let hash = if password.is_empty() { String::new() } else { bcrypt::hash(password, 4).unwrap() };
    let kind = if id == "root" { "root" } else { "user" };
    format!(
        "INSERT INTO users VALUES ('{id}', '{name}', '{hash}', '{kind}', 1, 0, '{permissions}',
         '{bookmarks}', '2024-01-01 00:00:00.000 +00:00');"
    )
}

fn book(id: &str, path: &str, title: &str, seconds: f64) -> String {
    format!(
        "INSERT INTO books VALUES ('b{id}', '{title}', NULL, NULL, 0, {seconds}, '[{{}}]');
         INSERT INTO bookAuthors VALUES ('l{id}', 'b{id}', 'author');
         INSERT INTO libraryItems VALUES ('i{id}', '{path}', 'b{id}', 'book', 'lib', 'folder');"
    )
}

fn progress(user: &str, book: &str, seconds: f64, finished: bool) -> String {
    let done = if finished { "'2024-05-05 10:00:00.250 +00:00'" } else { "NULL" };
    format!(
        "INSERT INTO mediaProgresses VALUES ('{user}{book}', 'b{book}', 'book', {seconds}, {finished}, 0, {done},
         '2024-05-01 10:00:00.000 +00:00', '2024-05-05 10:00:00.250 +00:00', '{user}');"
    )
}

/// 2024-05-05 10:00:00.250 in UTC.
const HEARD_AT: i64 = 1_714_903_200_250;

fn session(id: &str, user: &str, book: &str, listened: u32) -> String {
    format!(
        "INSERT INTO playbackSessions VALUES ('{id}', 'b{book}', 'book', 'exo', 1, 3, {listened}, '2024-05-04',
         '2024-05-05 09:00:00.000 +00:00', '2024-05-05 10:00:00.000 +00:00', '{user}', 'device');"
    )
}

impl Server {
    async fn upload(&self, token: &str, file: Vec<u8>) -> Reply {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/imports/audiobookshelf")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(file));
        self.raw(request.unwrap()).await
    }

    async fn apply(&self, trial: &Value, choices: Value) -> Reply {
        self.post(&format!("/imports/audiobookshelf/{}/apply", trial["id"].as_str().unwrap()), choices).await
    }

    fn uploads(&self) -> usize {
        std::fs::read_dir(self.data().join("imports")).map_or(0, Iterator::count)
    }

    async fn sign_in(&self, name: &str, password: &str) -> String {
        self.login(name, password).await.ok()["access_token"].as_str().unwrap().to_owned()
    }
}

fn person<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["people"].as_array().unwrap().iter().find(|p| p["username"] == name).unwrap()
}

/// Two audiobooks of six and four seconds, a folder deeper than the other server had them.
async fn with_books() -> (Server, String) {
    let server = Server::new().await;
    audio(&server.media("lib/fiction/Ann Author/One/1.mp3"), 6, &[]);
    audio(&server.media("lib/fiction/Ann Author/Two/1.mp3"), 4, &[]);
    let library = server.library("Books", "lib").await;
    (server, library)
}

#[tokio::test]
async fn a_trial_run_changes_nothing_and_the_import_does_what_it_said() {
    let (server, _) = with_books().await;
    let marks = r#"[{"libraryItemId":"i1","time":2,"title":" Here ","createdAt":1714903200000},{"odd":1}]"#;
    let file = backup(
        &[
            user("root", "admin", "their own password", OPEN, "[]"),
            user("ann", "ann", "short", OPEN, marks),
            book("1", "Ann Author/One", "One", 6.0),
            book("2", "Ann Author/Two", "Two", 4.0),
            book("3", "Ann Author/Three", "Three", 60.0),
            progress("root", "1", 3.0, false),
            progress("ann", "1", 2.5, false),
            progress("ann", "2", 0.0, true),
            progress("ann", "3", 9.0, false),
            progress("ann", "gone", 9.0, false),
            session("s1", "ann", "1", 30),
            session("s2", "ann", "3", 30),
            session("s3", "ann", "1", 0),
        ]
        .concat(),
    )
    .await;

    let trial = server.upload(&server.admin, file.clone()).await.ok();
    assert_eq!((&trial["applied"], &trial["source_version"]), (&json!(false), &json!("3.0.1")));
    let ann = person(&trial, "ann");
    assert_eq!(
        (&ann["action"], &ann["user_id"], &ann["role"]),
        (&json!("create"), &Value::Null, &json!("user"))
    );
    assert_eq!(ann["positions_saved"], 2);
    assert_eq!((&ann["bookmarks"], &ann["listening_sessions"]), (&json!(1), &json!(1)));
    let admin = person(&trial, "admin");
    assert_eq!((&admin["action"], &admin["positions_saved"]), (&json!("link"), &json!(1)));
    assert_eq!((&trial["books_found"], &trial["books_with_problems"]), (&json!(2), &json!(1)));
    let missing = json!([{ "title": "Three", "path": "Ann Author/Three", "reason": "not_found" }]);
    assert_eq!(trial["problems"], missing);
    assert_eq!(
        (&trial["left_out"]["deleted_books"], &trial["left_out"]["collections"]),
        (&json!(1), &json!(1))
    );
    let folder = &trial["folders"][0];
    assert_eq!((&folder["path"], &folder["books"]), (&json!("/audiobooks"), &json!(3)));
    assert_eq!(
        (&folder["found_in"][0]["library"], &folder["found_in"][0]["books"]),
        (&json!("Books"), &json!(2))
    );

    assert_eq!(server.get("/users").await.ok().as_array().unwrap().len(), 1);
    assert!(server.works("progress=started").await.is_empty());

    let done = server.apply(&trial, json!({})).await.ok();
    assert_eq!(done["applied"], true);
    for key in ["positions_saved", "bookmarks", "listening_sessions", "notes"] {
        assert_eq!(person(&done, "ann")[key], ann[key]);
    }
    assert_eq!(server.uploads(), 0, "the upload holds password hashes");
    server.apply(&trial, json!({})).await.fails(404, "import_not_found");

    // Everything is where the other server had it, with the old password, however short.
    let token = server.sign_in("ann", "short").await;
    let me = server.app(Method::GET, "/api/me", &token, None).await.ok();
    let places = me["mediaProgress"].as_array().unwrap();
    assert_eq!(places.len(), 2);
    let half = places.iter().find(|p| p["isFinished"] == false).unwrap();
    assert_eq!((&half["currentTime"], &half["lastUpdate"]), (&json!(2.5), &json!(HEARD_AT)));
    let whole = places.iter().find(|p| p["isFinished"] == true).unwrap();
    assert!(whole["currentTime"].as_f64().unwrap() >= 4.0, "{whole}");
    assert_eq!(whole["finishedAt"], HEARD_AT);
    assert_eq!(me["bookmarks"][0]["title"], "Here");
    let stats = server.app(Method::GET, "/api/me/listening-stats", &token, None).await.ok();
    assert_eq!(stats["days"], json!({ "2024-05-04": 30 }));
    assert_eq!(stats["recentSessions"][0]["deviceInfo"]["sdkVersion"], "34");

    // The administrator keeps their own password.
    server.login("admin", "their own password").await.fails(401, "bad_credentials");

    // Again, after listening on: nothing doubles, and the newer place stays.
    let book = half["libraryItemId"].as_str().unwrap();
    server
        .send(
            Method::PUT,
            &format!("/editions/{book}/progress"),
            &token,
            Some(json!({ "position_ms": 1000 })),
        )
        .await
        .ok();
    let again = server.upload(&server.admin, file).await.ok();
    let ann = person(&again, "ann");
    assert_eq!((&ann["action"], &ann["positions_saved"]), (&json!("link"), &json!(0)));
    assert_eq!((&ann["positions_already_here"], &ann["positions_newer_here"]), (&json!(1), &json!(1)));
    assert_eq!((&ann["bookmarks"], &ann["listening_sessions"]), (&json!(0), &json!(0)));
}

#[tokio::test]
async fn each_person_goes_where_the_administrator_says() {
    let (server, library) = with_books().await;
    server.library("Private", "private").await;
    let some = r#"{"download":false,"accessAllTags":true,"librariesAccessible":["lib","other"]}"#;
    let tags = r#"{"accessAllLibraries":true,"accessAllTags":false}"#;
    let mut rows = [
        user("root", "boss", "their own password", OPEN, "[]"),
        user("one", "ann", "first password", some, "[]"),
        user("two", "ANN", "second password", OPEN, "[]"),
        user("kid", "kid", "kid password", tags, "[]"),
        user("sso", "sso", "", OPEN, "[]"),
        user("x", "x", "one letter only", OPEN, "[]"),
        user("off", "off", "off password", OPEN, "[]"),
        user("odd", "odd", "odd password", "not json", "not json"),
        book("1", "Ann Author/One", "One", 6.0),
        book("2", "Ann Author/Two", "Two", 4.0),
    ]
    .concat();
    for id in ["root", "one", "two"] {
        rows += &progress(id, "1", 3.0, false);
    }
    rows += "UPDATE users SET isActive = 0 WHERE id = 'off';";
    let trial = server.upload(&server.admin, backup(&rows).await).await.ok();
    let notes = |name: &str| person(&trial, name)["notes"].clone();
    assert_eq!(notes("ANN"), json!(["username_taken"]));
    assert_eq!(notes("x"), json!(["invalid_username"]));
    assert_eq!(notes("kid"), json!(["limited_content"]));
    assert_eq!(notes("sso"), json!(["needs_password"]));
    assert_eq!(notes("off"), json!(["turned_off"]));
    assert_eq!(person(&trial, "boss")["role"], "admin");
    assert_eq!(person(&trial, "ann")["libraries"], json!(["Books"]));
    assert_eq!(person(&trial, "odd")["libraries"], json!([]), "unreadable permissions allow nothing");

    let users = server.get("/users").await.ok();
    let me = users[0]["id"].as_str().unwrap();
    let id = trial["id"].as_str().unwrap();
    let preview = format!("/imports/audiobookshelf/{id}/preview");
    let link = |to: &str| json!({ "people": [{ "source_id": "root", "action": "link", "user_id": to }] });
    server.post(&preview, link("nobody")).await.fails(422, "user_not_found");
    let stranger = json!({ "people": [{ "source_id": "who", "action": "skip" }] });
    server.post(&preview, stranger).await.fails(422, "person_not_found");
    assert_eq!(person(&server.post(&preview, link(me)).await.ok(), "boss")["positions_saved"], 1);

    let choices = json!({ "people": [
        { "source_id": "root", "action": "link", "user_id": me },
        { "source_id": "two", "action": "link", "user_id": me },
        { "source_id": "odd", "action": "skip" },
    ] });
    let done = server.apply(&trial, choices).await.ok();
    assert_eq!(person(&done, "ANN")["positions_already_here"], 1);
    let users = server.get("/users").await.ok();
    let names: Vec<&str> =
        users.as_array().unwrap().iter().map(|u| u["username"].as_str().unwrap()).collect();
    assert_eq!(names, ["admin", "ann", "kid", "off", "sso"]);
    let ann = &users[1];
    assert_eq!((&ann["library_ids"], &ann["can_download"]), (&json!([library]), &json!(false)));
    assert_eq!(server.works("progress=started").await.len(), 1);

    let token = server.sign_in("ann", "first password").await;
    let works = server.send(Method::GET, "/works", &token, None).await.ok();
    assert_eq!(works["items"].as_array().unwrap().len(), 2);
    for (name, password) in [("kid", "kid password"), ("off", "off password"), ("sso", ""), ("sso", "!")] {
        server.login(name, password).await.fails(401, "bad_credentials");
    }
}

#[tokio::test]
async fn a_position_at_the_very_start_gives_way_to_the_imported_one() {
    let (server, _) = with_books().await;
    let file = backup(
        &[
            user("root", "admin", "their own password", OPEN, "[]"),
            book("1", "Ann Author/One", "One", 6.0),
            progress("root", "1", 3.0, false),
        ]
        .concat(),
    )
    .await;
    let works = server.works("sort=title").await;
    let work = server.get(&format!("/works/{}", works[0]["id"].as_str().unwrap())).await.ok();
    let path = format!("/editions/{}/progress", work["editions"][0]["id"].as_str().unwrap());
    server.put(&path, json!({ "position_ms": 0 })).await.ok();

    let trial = server.upload(&server.admin, file).await.ok();
    assert_eq!(person(&trial, "admin")["positions_saved"], 1);
    server.apply(&trial, json!({})).await.ok();
    assert_eq!(server.get(&path).await.ok()["position_ms"], 3000);
}

#[tokio::test]
async fn another_recording_gets_no_position() {
    let (server, _) = with_books().await;
    let marks = r#"[{"libraryItemId":"i1","time":2,"title":"Here"}]"#;
    let file = backup(
        &[
            user("ann", "ann", "ann password", OPEN, marks),
            book("1", "Ann Author/One", "One", 60.0),
            book("2", "Ann Author/Two", "Two", 90.0),
            progress("ann", "1", 3.0, false),
            progress("ann", "2", 90.0, true),
            session("s1", "ann", "1", 30),
        ]
        .concat(),
    )
    .await;
    let trial = server.upload(&server.admin, file).await.ok();
    let ann = person(&trial, "ann");
    assert_eq!((&ann["positions_saved"], &ann["bookmarks"]), (&json!(1), &json!(0)));
    assert_eq!(ann["listening_sessions"], 1);
    assert_eq!(trial["problems"][0]["reason"], "different_length");
    assert_eq!(trial["books_with_problems"], 2);
}

#[tokio::test]
async fn an_imported_password_is_replaced_by_a_stronger_hash_at_sign_in() {
    let (server, _) = with_books().await;
    let file = backup(&user("ann", "ann", "short", OPEN, "[]")).await;
    let trial = server.upload(&server.admin, file).await.ok();
    server.apply(&trial, json!({})).await.ok();
    let hash = async || -> String {
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = 'ann'")
            .fetch_one(&server.inner.db.write)
            .await
            .unwrap()
    };
    assert!(hash().await.starts_with("$2"));
    server.login("ann", "Short").await.fails(401, "bad_credentials");
    assert!(hash().await.starts_with("$2"));
    server.sign_in("ann", "short").await;
    assert!(hash().await.starts_with("$argon2id$"));
    server.sign_in("ann", "short").await;
    server.login("ann", "Short").await.fails(401, "bad_credentials");
}

#[tokio::test]
async fn refuses_what_is_not_a_backup_and_keeps_none() {
    let (server, _) = with_books().await;
    let reader = server.user("reader", &[], true).await;
    let good = backup(&user("ann", "ann", "ann password", OPEN, "[]")).await;
    server.upload(&reader, good.clone()).await.fails(403, "forbidden");
    server.upload("", good.clone()).await.fails(401, "unauthorized");
    let other_zip = {
        let mut out = std::io::Cursor::new(Vec::new());
        zip::ZipWriter::new(&mut out).finish().unwrap();
        out.into_inner()
    };
    for bad in
        [Vec::new(), b"hello".to_vec(), other_zip, backup_of(b"hello"), good[..good.len() / 2].to_vec()]
    {
        server.upload(&server.admin, bad).await.fails(422, "not_a_backup");
    }
    let mut broken = b"SQLite format 3\0".to_vec();
    broken.resize(8192, 7);
    server.upload(&server.admin, backup_of(&broken)).await.fails(422, "unreadable_backup");
    let ours = std::fs::read(server.data().join("shelfphonic.db")).unwrap();
    server.upload(&server.admin, backup_of(&ours)).await.fails(422, "unreadable_backup");
    assert_eq!(server.uploads(), 0);

    // Thrown away on request, and by a restart.
    let trial = server.upload(&server.admin, good.clone()).await.ok();
    let path = format!("/imports/audiobookshelf/{}", trial["id"].as_str().unwrap());
    assert_eq!(server.delete(&path).await.status, 204);
    server.delete(&path).await.fails(404, "import_not_found");
    server.delete("/imports/audiobookshelf/..%2F..%2Fshelfphonic").await.fails(404, "import_not_found");
    server.upload(&server.admin, good).await.ok();
    assert_eq!(server.uploads(), 1);
    let server = server.restart(|_| {}).await;
    assert_eq!(server.uploads(), 0);
}

#[tokio::test]
async fn collections_and_playlists_come_with_their_owners() {
    let (server, _) = with_books().await;
    let file = backup(
        &[
            user("root", "admin", "their own password", OPEN, "[]"),
            user("ann", "ann", "ann password", OPEN, "[]"),
            user("bob", "bob", "bob password", OPEN, "[]"),
            book("1", "Ann Author/One", "One", 6.0),
            // Another recording: it has no positions to offer, but it is the same book.
            book("2", "Ann Author/Two", "Two", 90.0),
            "INSERT INTO collections VALUES ('c1', 'Set', 'Both', '2024-01-01 00:00:00.000 +00:00');
             INSERT INTO collectionBooks VALUES ('c1', 'b2', 1);
             INSERT INTO collectionBooks VALUES ('c1', 'bgone', 2);
             INSERT INTO collectionBooks VALUES ('c1', 'b1', 3);
             INSERT INTO playlists VALUES ('p1', 'Commute', NULL, NULL, 'ann');
             INSERT INTO playlistMediaItems VALUES ('p1', 'b1', 'book', 1);
             INSERT INTO playlists VALUES ('p2', 'Nothing here', NULL, NULL, 'ann');
             INSERT INTO playlistMediaItems VALUES ('p2', 'bgone', 'book', 1);
             INSERT INTO playlists VALUES ('p3', 'Not wanted', NULL, NULL, 'bob');
             INSERT INTO playlistMediaItems VALUES ('p3', 'b1', 'book', 1);"
                .to_owned(),
        ]
        .concat(),
    )
    .await;
    let skip = json!({ "people": [{ "source_id": "bob", "action": "skip" }] });

    let trial = server.upload(&server.admin, file.clone()).await.ok();
    let id = trial["id"].as_str().unwrap();
    let preview = server.post(&format!("/imports/audiobookshelf/{id}/preview"), skip.clone()).await.ok();
    assert_eq!(preview["collections"], 1);
    assert_eq!(person(&preview, "ann")["playlists"], 1);
    assert_eq!(
        (&preview["left_out"]["collections"], &preview["left_out"]["playlists"]),
        (&json!(1), &json!(2))
    );
    assert_eq!(server.get("/lists").await.ok(), json!([]));

    server.apply(&trial, skip.clone()).await.ok();
    let sets = server.get("/lists?kind=collection").await.ok();
    assert_eq!((&sets[0]["name"], &sets[0]["description"]), (&json!("Set"), &json!("Both")));
    assert_eq!(sets[0]["created_at"], 1_704_067_200_000_i64);
    let detail = server.get(&format!("/lists/{}", sets[0]["id"].as_str().unwrap())).await.ok();
    let titles: Vec<&Value> =
        detail["entries"].as_array().unwrap().iter().map(|e| &e["work"]["title"]).collect();
    assert_eq!(titles, ["Two", "One"]);
    let token = server.sign_in("ann", "ann password").await;
    let mine = server.send(Method::GET, "/lists?kind=playlist", &token, None).await.ok();
    assert_eq!(mine.as_array().unwrap().len(), 1);
    assert_eq!(mine[0]["name"], "Commute");

    // Again: nothing doubles.
    let again = server.upload(&server.admin, file).await.ok();
    let report = server.apply(&again, skip).await.ok();
    assert_eq!(report["collections"], 0);
    assert_eq!(person(&report, "ann")["playlists"], 0);
    assert_eq!(server.get("/lists").await.ok().as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_backup_from_before_book_lengths_were_stored_adds_up_the_files() {
    let (server, _) = with_books().await;
    // As 2.3.0 has it. The file left out of the book doesn't count, and nonsense does no harm.
    let files = r#"[{"duration":2.5},{"duration":3.5},{"duration":99,"exclude":true},"odd"]"#;
    let file = backup(
        &[
            "ALTER TABLE books DROP COLUMN duration; DELETE FROM migrationsMeta;".to_owned(),
            user("root", "admin", "their own password", OPEN, "[]"),
            format!(
                "INSERT INTO books VALUES ('b1', 'One', NULL, NULL, 0, '{files}');
                 INSERT INTO libraryItems VALUES ('i1', 'Ann Author/One', 'b1', 'book', 'lib', 'folder');"
            ),
            progress("root", "1", 3.0, false),
        ]
        .concat(),
    )
    .await;

    let trial = server.upload(&server.admin, file).await.ok();
    assert_eq!(trial["source_version"], Value::Null);
    // The length agrees with the book here, so the position comes over.
    assert_eq!(person(&trial, "admin")["positions_saved"], 1);
}

#[tokio::test]
async fn an_import_cannot_take_the_server_past_its_limit_on_accounts() {
    let token = "0123456789abcdef0123456789abcdef";
    let mut server = Server::fresh(|config| config.management_token = Some(token.into())).await;
    let body = json!({ "username": "admin", "password": crate::support::PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    let limits = json!({ "max_users": 2 });
    server.app(Method::PUT, "/management/v1/limits", token, Some(limits)).await.ok();

    let rows = user("a", "anna", "password one", OPEN, "[]") + &user("b", "ben", "password two", OPEN, "[]");
    let trial = server.upload(&server.admin, backup(&rows).await).await.ok();
    server.apply(&trial, json!({})).await.fails(409, "user_limit");
    // All or nothing.
    assert_eq!(server.get("/users").await.ok().as_array().unwrap().len(), 1);
    server.app(Method::PUT, "/management/v1/limits", token, Some(json!({ "max_users": 3 }))).await.ok();
    server.apply(&trial, json!({})).await.ok();
    assert_eq!(server.get("/users").await.ok().as_array().unwrap().len(), 3);
}
