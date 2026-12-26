use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::support::{Server, audio, epub, m4b, png};

fn names(list: &Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn reads_a_tagged_audiobook() {
    let server = Server::new().await;
    m4b(&server.media("lib/book.m4b"));
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    assert_eq!(work["title"], "The Left Hand of Darkness");
    assert_eq!(names(&work["authors"]), ["Ursula K. Le Guin"]);
    assert_eq!(names(&work["genres"]), ["Science Fiction"]);
    assert_eq!(work["description"], "Winter.");
    let edition = &work["editions"][0];
    assert_eq!(edition["kind"], "audiobook");
    assert_eq!(names(&edition["narrators"]), ["George Guidall"]);
    assert_eq!(edition["files"][0]["name"], "book.m4b");
    let duration = edition["duration_ms"].as_i64().unwrap();
    assert!((2900..3200).contains(&duration), "{duration}");
    let chapters = edition["chapters"].as_array().unwrap();
    assert_eq!(chapters.len(), 2);
    assert_eq!(chapters[1]["title"], "The Place Inside");
    assert_eq!(chapters[1]["start_ms"], 1000);

    let version = work["cover"]["version"].as_str().unwrap();
    let id = work["id"].as_str().unwrap();
    let cover = server.get(&format!("/works/{id}/cover?v={version}")).await;
    assert_eq!(cover.headers["content-type"], "image/jpeg");
    assert!(cover.headers["cache-control"].to_str().unwrap().contains("immutable"));
    assert_eq!(&cover.bytes[..2], [0xff, 0xd8]);
}

#[tokio::test]
async fn joins_tracks_and_guesses_from_folders() {
    let server = Server::new().await;
    let book = "lib/Terry Pratchett/Discworld/Book 5 - Sourcery (1988) {Nigel Planer}";
    // File names sort the wrong way round; the track numbers are right.
    audio(&server.media(&format!("{book}/a.mp3")), 1, &[("track", "2"), ("title", "Second")]);
    audio(&server.media(&format!("{book}/b.mp3")), 2, &[("track", "1"), ("title", "First")]);
    std::fs::write(server.media(&format!("{book}/cover.jpg")), png(100, 100)).unwrap();
    epub(&server.media(&format!("{book}/Sourcery.epub")), "Sourcery: A Novel", "Pratchett");
    server.library("Books", "lib").await;

    let work = server.only_work().await;
    assert_eq!(work["title"], "Sourcery");
    assert_eq!(names(&work["authors"]), ["Terry Pratchett"]);
    assert_eq!(names(&work["series"]), ["Discworld"]);
    assert_eq!(work["series"][0]["sequence"], "5");
    assert_eq!(work["published_year"], 1988);
    assert_eq!(work["cover"]["width"], 100, "cover.jpg wins over the EPUB's cover");
    assert_eq!(work["kinds"], json!(["audiobook", "ebook"]));
    let chapters = work["editions"][0]["chapters"].as_array().unwrap();
    let titles: Vec<_> = chapters.iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["First", "Second"]);
    assert_eq!(chapters[0]["end_ms"], chapters[1]["start_ms"]);

    let series = server.get("/series").await.ok();
    assert_eq!((&series[0]["name"], &series[0]["work_count"]), (&json!("Discworld"), &json!(1)));
}

#[tokio::test]
async fn a_corrupt_file_is_reported_and_does_not_stop_the_scan() {
    let server = Server::new().await;
    std::fs::create_dir_all(server.media("lib")).unwrap();
    std::fs::write(server.media("lib/broken.mp3"), b"this is not audio").unwrap();
    std::fs::write(server.media("lib/broken.epub"), b"PK nope").unwrap();
    // A playlist in disguise must not make FFprobe open other files.
    let playlist = "#EXTM3U\n#EXTINF:1,\nfile:///etc/passwd\n#EXT-X-ENDLIST\n";
    std::fs::write(server.media("lib/playlist.mp3"), playlist).unwrap();
    epub(&server.media("lib/good.epub"), "Good", "Ann");
    server.library("Books", "lib").await;
    let job = &server.jobs().await[0];
    assert_eq!(job["progress"]["unreadable_files"], 3, "{job}");
    assert_eq!(server.works("").await.len(), 3, "broken.mp3 and broken.epub share a name");
    let broken = server.works("q=playlist").await[0]["id"].as_str().unwrap().to_owned();
    let work = server.get(&format!("/works/{broken}")).await.ok();
    assert!(work["editions"][0]["files"][0]["error"].is_string());
}

#[tokio::test]
async fn unchanged_files_are_not_read_again() {
    let server = Server::new().await;
    audio(&server.media("lib/A/B/1.mp3"), 1, &[]);
    let library = server.library("Books", "lib").await;
    // FFprobe is gone now, so reading any audio would fail the scan.
    let server = server.restart(|c| c.ffprobe = "no-such-program".into()).await;
    let job = server.scan(&library).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(job["progress"]["unchanged"], 1);
    let job = server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(job["state"], "failed");
    assert!(job["error"].as_str().unwrap().contains("FFprobe"));
    assert_eq!(server.works("available=true").await.len(), 1);
}

#[tokio::test]
async fn a_moved_book_keeps_its_identity_and_edits() {
    let server = Server::new().await;
    audio(&server.media("lib/A/Old Name/1.mp3"), 1, &[]);
    audio(&server.media("lib/A/Old Name/2.mp3"), 2, &[]);
    let library = server.library("Books", "lib").await;
    let before = server.only_work().await;
    let id = before["id"].as_str().unwrap();
    let edits = json!({ "title": "My Title", "authors": ["Someone Else"],
                        "series": [{ "name": "Saga", "sequence": "1.5" }] });
    server.patch(&format!("/works/{id}"), edits).await.ok();

    std::fs::create_dir_all(server.media("lib/B")).unwrap();
    std::fs::rename(server.media("lib/A/Old Name"), server.media("lib/B/New Name")).unwrap();
    let job = server.scan(&library).await;
    assert_eq!((&job["progress"]["moved"], &job["progress"]["added"]), (&json!(1), &json!(0)), "{job}");
    assert_eq!(job["progress"]["missing"], 0);

    let after = server.only_work().await;
    assert_eq!(after["id"], id);
    assert_eq!(after["title"], "My Title");
    assert_eq!(names(&after["authors"]), ["Someone Else"]);
    assert_eq!(after["series"][0]["sequence"], "1.5");
    assert_eq!(after["editions"][0]["files"][0]["id"], before["editions"][0]["files"][0]["id"]);
    assert_eq!(after["locked_fields"], json!(["authors", "series", "title"]));
}

#[tokio::test]
async fn locks_can_be_released() {
    let server = Server::new().await;
    epub(&server.media("lib/a.epub"), "From File", "Ann");
    let library = server.library("Books", "lib").await;
    let id = server.only_work().await["id"].as_str().unwrap().to_owned();
    server.patch(&format!("/works/{id}"), json!({ "title": "Mine", "published_year": 1900 })).await.ok();
    server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(server.only_work().await["title"], "Mine");
    server.patch(&format!("/works/{id}"), json!({ "unlock": ["title"] })).await.ok();
    server.scan_with(&library, json!({ "full": true })).await;
    let work = server.only_work().await;
    assert_eq!((&work["title"], &work["published_year"]), (&json!("From File"), &json!(1900)));
    // null clears; leaving a field out does not.
    let work = server.patch(&format!("/works/{id}"), json!({ "published_year": null })).await.ok();
    assert_eq!((&work["title"], &work["published_year"]), (&json!("From File"), &json!(null)));
}

#[tokio::test]
async fn merging_and_splitting_survive_scans() {
    let server = Server::new().await;
    epub(&server.media("lib/x/one.epub"), "One", "Ann");
    epub(&server.media("lib/y/two.epub"), "Two", "Bob");
    let library = server.library("Books", "lib").await;
    let works = server.works("sort=title").await;
    let id = |i: usize| works[i]["id"].as_str().unwrap().to_owned();
    let merged = server.post(&format!("/works/{}/merge", id(0)), json!({ "work_ids": [id(1)] })).await.ok();
    assert_eq!(merged["title"], "One");
    assert_eq!(merged["editions"].as_array().unwrap().len(), 2);
    server.scan_with(&library, json!({ "full": true })).await;
    let merged = server.only_work().await;
    assert_eq!(merged["editions"].as_array().unwrap().len(), 2);
    assert_eq!(names(&server.get("/authors").await.ok()), ["Ann"], "unused authors are removed");

    let edition = merged["editions"][1]["id"].as_str().unwrap();
    let split = server.post(&format!("/editions/{edition}/split"), json!({})).await.ok();
    assert_ne!(split["id"], merged["id"]);
    server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(server.works("").await.len(), 2);
    let edition = split["editions"][0]["id"].as_str().unwrap();
    server.post(&format!("/editions/{edition}/split"), json!({})).await.fails(422, "only_edition");
}

#[tokio::test]
async fn search_filters_and_pages() {
    let server = Server::new().await;
    for (title, author) in
        [("The Émigré Café", "Zoë Brontë"), ("Alpha", "Ann Lee"), ("Beta", "Ann Lee"), ("A Gamma", "Bob Ray")]
    {
        epub(&server.media(&format!("lib/{title}.epub")), title, author);
    }
    server.library("Books", "lib").await;
    let titles = async |query: &str| -> Vec<String> {
        let works = server.works(query).await;
        works.iter().map(|w| w["title"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(titles("q=emigre").await, ["The Émigré Café"]);
    assert_eq!(titles("q=bronte%20caf").await, ["The Émigré Café"]);
    assert_eq!(titles("q=%22%20OR%20*").await.len(), 0);
    assert_eq!(titles("q=9780306406157").await.len(), 4);
    assert_eq!(titles("").await, ["Alpha", "Beta", "The Émigré Café", "A Gamma"], "articles are ignored");
    assert_eq!(titles("sort=author").await, ["The Émigré Café", "Alpha", "Beta", "A Gamma"]);
    assert_eq!(titles("page_size=3&page=2").await, ["A Gamma"]);
    let authors = server.get("/authors").await.ok();
    let ann = authors.as_array().unwrap().iter().find(|a| a["name"] == "Ann Lee").unwrap();
    assert_eq!(ann["work_count"], 2);
    let query = format!("author={}&order=desc", ann["id"].as_str().unwrap());
    assert_eq!(titles(&query).await, ["Beta", "Alpha"]);
    server.get("/works?sort=relevance").await.fails(422, "invalid_sort");
    server.get("/works?colour=red").await.fails(400, "invalid_request");
}

#[tokio::test]
async fn serves_exact_byte_ranges() {
    let server = Server::new().await;
    epub(&server.media("lib/a.epub"), "A", "Ann");
    server.library("Books", "lib").await;
    let bytes = std::fs::read(server.media("lib/a.epub")).unwrap();
    let id = server.only_work().await["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();
    let fetch = |headers: &[(&str, &str)]| {
        let mut request = Request::get(format!("/api/v1/files/{id}/content"))
            .header("authorization", format!("Bearer {}", server.admin))
            .header("accept-encoding", "gzip");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        server.raw(request.body(Body::empty()).unwrap())
    };
    let whole = fetch(&[]).await;
    assert_eq!((whole.status.as_u16(), &whole.bytes), (200, &bytes));
    assert_eq!(whole.headers["accept-ranges"], "bytes");
    assert!(!whole.headers.contains_key("content-encoding"));
    let etag = whole.headers["etag"].to_str().unwrap();

    let part = fetch(&[("range", "bytes=10-19")]).await;
    assert_eq!((part.status.as_u16(), &part.bytes[..]), (206, &bytes[10..20]));
    assert_eq!(part.headers["content-range"], format!("bytes 10-19/{}", bytes.len()).as_str());
    assert_eq!(part.headers["content-length"], "10");
    let tail = fetch(&[("range", "bytes=-5")]).await;
    assert_eq!(&tail.bytes[..], &bytes[bytes.len() - 5..]);
    let beyond = fetch(&[("range", "bytes=99999999-")]).await;
    assert_eq!(beyond.status.as_u16(), 416);
    assert_eq!(beyond.headers["content-range"], format!("bytes */{}", bytes.len()).as_str());

    assert_eq!(fetch(&[("range", "bytes=0-1"), ("if-range", etag)]).await.status.as_u16(), 206);
    assert_eq!(fetch(&[("range", "bytes=0-1"), ("if-range", "\"old\"")]).await.status.as_u16(), 200);
    assert_eq!(fetch(&[("if-none-match", etag)]).await.status.as_u16(), 304);
}

#[tokio::test]
async fn downloads_need_permission() {
    let server = Server::new().await;
    epub(&server.media("lib/a.epub"), "A", "Ann");
    let library = server.library("Books", "lib").await;
    let id = server.only_work().await["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();
    let token = server.user("viewer", &[&library], false).await;
    let reply = server.send(axum::http::Method::GET, &format!("/files/{id}/content"), &token, None).await;
    reply.fails(403, "forbidden");
}

#[tokio::test]
async fn reads_what_an_fb2_book_says_and_reports_a_broken_mobi() {
    let server = Server::new().await;
    std::fs::create_dir_all(server.media("lib")).unwrap();
    let fb2 = r#"<?xml version="1.0"?><FictionBook><description><title-info>
        <author><first-name>Ann</first-name><last-name>Lee</last-name></author>
        <book-title>Ash and Ember</book-title><annotation><p>Fire.</p></annotation>
        <lang>en</lang><sequence name="Fires" number="2"/>
        </title-info></description></FictionBook>"#;
    std::fs::write(server.media("lib/a.fb2"), fb2).unwrap();
    std::fs::write(server.media("lib/b.mobi"), b"not a book").unwrap();
    server.library("Books", "lib").await;

    let found = server.works("q=ember").await;
    let work = server.get(&format!("/works/{}", found[0]["id"].as_str().unwrap())).await.ok();
    assert_eq!(work["title"], "Ash and Ember");
    assert_eq!(names(&work["authors"]), ["Ann Lee"]);
    assert_eq!(work["description"], "Fire.");
    assert_eq!((&work["series"][0]["name"], &work["series"][0]["sequence"]), (&json!("Fires"), &json!("2")));
    assert_eq!(work["editions"][0]["language"], "en");
    assert!(work["editions"][0]["files"][0]["error"].is_null());

    let broken = server.works("q=b").await;
    let broken = broken.iter().find(|w| w["title"] == "b").unwrap()["id"].as_str().unwrap();
    let broken = server.get(&format!("/works/{broken}")).await.ok();
    let error = broken["editions"][0]["files"][0]["error"].as_str().unwrap();
    assert!(error.contains("MOBI"), "{error}");
}

/// The names and contents of what is in a ZIP.
pub(crate) fn unzipped(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|n| {
            let mut file = archive.by_index(n).unwrap();
            let mut content = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut content).unwrap();
            (file.name().unwrap().into_owned(), content)
        })
        .collect()
}

#[tokio::test]
async fn a_whole_book_is_downloaded_as_one_zip() {
    let server = Server::new().await;
    for (disc, name, seconds) in [("CD1", "01", 2), ("CD1", "02", 2), ("CD2", "01", 3)] {
        audio(&server.media(&format!("lib/Ann/Tides/{disc}/{name}.mp3")), seconds, &[("album", "Tides")]);
    }
    // Padded, so that a download nobody reads can't have been written out whole.
    let first = server.media("lib/Ann/Tides/CD1/01.mp3");
    let mut padded = std::fs::read(&first).unwrap();
    padded.resize(padded.len() + 4 * 1024 * 1024, 0);
    std::fs::write(&first, padded).unwrap();
    let library = server.library("Books", "lib").await;
    let work = server.only_work().await;
    let edition = &work["editions"][0];
    let path = format!("/editions/{}/download", edition["id"].as_str().unwrap());

    let reply = server.get(&path).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers["content-type"], "application/zip");
    assert_eq!(reply.headers["content-disposition"], "attachment; filename*=UTF-8''Tides.zip");
    let found = unzipped(&reply.bytes);
    let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["CD1/01.mp3", "CD1/02.mp3", "CD2/01.mp3"]);
    for (name, content) in &found {
        let original = std::fs::read(server.media(&format!("lib/Ann/Tides/{name}"))).unwrap();
        assert!(*content == original, "{name} came out changed");
    }

    server.send(Method::GET, &path, "", None).await.fails(401, "unauthorized");
    let listener = server.user("listener", &[&library], false).await;
    server.send(Method::GET, &path, &listener, None).await.fails(403, "forbidden");
    let outsider = server.user("outsider", &[], true).await;
    server.send(Method::GET, &path, &outsider, None).await.fails(404, "edition_not_found");

    // Only so many at once: one that isn't being read holds its place.
    let ask = || {
        let request = Request::get(format!("/api/v1{path}"))
            .header("authorization", format!("Bearer {}", server.admin))
            .body(Body::empty())
            .unwrap();
        server.router.clone().oneshot(request)
    };
    let mut unread = Vec::new();
    for _ in 0..4 {
        let response = ask().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        unread.push(response);
    }
    server.get(&path).await.fails(503, "busy");
    // Giving up frees the places.
    drop(unread);
    for n in 0.. {
        if server.get(&path).await.status == StatusCode::OK {
            break;
        }
        assert!(n < 200, "the places were not given back");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    std::fs::remove_file(server.media("lib/Ann/Tides/CD2/01.mp3")).unwrap();
    server.get(&path).await.fails(404, "file_missing");
}

/// One empty page, 300 by 400 points. Enough for Poppler, which repairs the missing table.
const ONE_PAGE: &[u8] = b"%PDF-1.4\n1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n\
    2 0 obj\n<</Type/Pages/Kids[3 0 R]/Count 1>>\nendobj\n\
    3 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 400]>>\nendobj\n\
    trailer\n<</Root 1 0 R>>\n%%EOF\n";

fn paper(server: &Server, folder: &str) {
    let dir = server.media(folder);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Paper.pdf"), ONE_PAGE).unwrap();
}

/// Linux, where CI and the container run it, must have it.
fn has_pdftoppm() -> bool {
    let found = std::process::Command::new("pdftoppm").arg("-v").output().is_ok();
    if !found && cfg!(target_os = "linux") {
        panic!("these tests need Poppler's pdftoppm");
    }
    found
}

#[tokio::test]
async fn a_pdf_without_a_cover_gets_its_first_page() {
    let drawn = has_pdftoppm();
    let server = Server::new().await;
    paper(&server, "lib/Bare");
    paper(&server, "lib/Dressed");
    std::fs::write(server.media("lib/Dressed/cover.jpg"), png(100, 100)).unwrap();
    server.library("Books", "lib").await;

    let cover = async |title: &str| server.works(&format!("q={title}")).await[0]["cover"].clone();
    assert_eq!(cover("Dressed").await["width"], 100, "a picture in the folder wins");
    let bare = cover("Bare").await;
    if drawn {
        assert_eq!((&bare["width"], &bare["height"]), (&json!(900), &json!(1200)));
        let id = server.works("q=Bare").await[0]["id"].as_str().unwrap().to_owned();
        let version = bare["version"].as_str().unwrap();
        let file = server.get(&format!("/works/{id}/cover?v={version}")).await;
        assert_eq!((file.status.as_u16(), &file.bytes[..2]), (200, &[0xff, 0xd8][..]));
    } else {
        assert_eq!(bare, json!(null));
    }
}

#[tokio::test]
async fn without_pdftoppm_a_pdf_has_no_cover_and_is_not_at_fault() {
    let server = Server::fresh(|config| config.pdftoppm = "no-such-pdftoppm".into()).await.set_up().await;
    paper(&server, "lib/Bare");
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    assert_eq!(work["cover"], json!(null));
    assert_eq!(work["editions"][0]["files"][0]["error"], json!(null));
}
