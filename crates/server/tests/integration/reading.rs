use std::io::Write;
use std::path::Path;

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};

use crate::support::{Server, audio, png};

fn zip(path: &Path, files: &[(&str, &[u8])]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

/// Two chapters, one with a script in it, and a contents page.
pub fn readable_epub(path: &Path) {
    let opf = "<package><metadata><dc:title>Text</dc:title></metadata><manifest>\
        <item id=\"n\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\
        <item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"b\" href=\"b.xhtml\" media-type=\"application/xhtml+xml\"/>\
        </manifest><spine><itemref idref=\"a\"/><itemref idref=\"b\"/></spine></package>";
    let container = "<container><rootfiles><rootfile full-path=\"b.opf\"/></rootfiles></container>";
    let nav = "<html xmlns:epub=\"e\"><body><nav epub:type=\"toc\"><ol>\
        <li><a href=\"a.xhtml\">One</a></li><li><a href=\"b.xhtml\">Two</a></li></ol></nav></body></html>";
    zip(
        path,
        &[
            ("META-INF/container.xml", container.as_bytes()),
            ("b.opf", opf.as_bytes()),
            ("nav.xhtml", nav.as_bytes()),
            ("a.xhtml", b"<html><body><h1>One</h1><script>alert(1)</script></body></html>"),
            ("b.xhtml", b"<html><body><h1>Two</h1></body></html>"),
            ("picture.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>"),
            ("code.js", b"alert(1)"),
        ],
    );
}

fn comic(path: &Path) {
    let first = png(300, 450);
    let second = png(200, 100);
    zip(path, &[("02.png", &second), ("01.png", &first)]);
}

async fn edition(server: &Server, title: &str) -> Value {
    let id = server.works(&format!("q={title}")).await[0]["id"].as_str().unwrap().to_owned();
    server.get(&format!("/works/{id}")).await.ok()["editions"][0].clone()
}

async fn library() -> (Server, String) {
    let server = Server::new().await;
    readable_epub(&server.media("lib/Words/Words.epub"));
    comic(&server.media("lib/Pictures/Pictures.cbz"));
    std::fs::create_dir_all(server.media("lib/Paper")).unwrap();
    std::fs::write(server.media("lib/Paper/Paper.pdf"), b"%PDF-1.4 paper").unwrap();
    std::fs::write(server.media("lib/Paper/Broken.mobi"), b"mobi").unwrap();
    audio(&server.media("lib/Sound/Sound.mp3"), 2, &[]);
    let library = server.library("Books", "lib").await;
    (server, library)
}

#[tokio::test]
async fn a_comic_is_a_book_with_pages_and_a_cover() {
    let (server, _) = library().await;
    let comic = edition(&server, "Pictures").await;
    assert_eq!((&comic["kind"], &comic["page_count"]), (&json!("ebook"), &json!(2)));
    let work = &server.works("q=Pictures").await[0];
    assert_eq!((&work["cover"]["width"], &work["cover"]["height"]), (&json!(300), &json!(450)));

    let id = comic["id"].as_str().unwrap();
    let book = server.get(&format!("/editions/{id}/book")).await.ok();
    assert_eq!((&book["format"], &book["pages"]), (&json!("comic"), &json!(2)));
    let page = server.get(&format!("/editions/{id}/book/pages/1")).await;
    assert_eq!((page.status.as_u16(), page.headers["content-type"].to_str().unwrap()), (200, "image/png"));
    assert!(page.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    assert_eq!(page.bytes, png(300, 450));
    server.get(&format!("/editions/{id}/book/pages/3")).await.fails(404, "entry_not_found");
    server.get(&format!("/editions/{id}/book/pages/0")).await.fails(404, "entry_not_found");
    server.get(&format!("/editions/{id}/book/resource?path=01.png")).await.fails(422, "wrong_format");
}

#[tokio::test]
async fn an_epub_is_given_out_in_parts_that_cannot_run() {
    let (server, _) = library().await;
    let id = edition(&server, "Words").await["id"].as_str().unwrap().to_owned();
    let book = server.get(&format!("/editions/{id}/book")).await.ok();
    assert_eq!(book["chapters"][0]["path"], "a.xhtml");
    assert_eq!(book["contents"][1], json!({ "title": "Two", "chapter": 1, "anchor": null, "depth": 0 }));

    let part = |name: &str| format!("/editions/{id}/book/resource?path={name}");
    // As a browser asks: compressed, which reads the reply differently.
    let request = axum::http::Request::get(format!("/api/v1{}", part("a.xhtml")))
        .header("authorization", format!("Bearer {}", server.admin))
        .header("accept-encoding", "gzip")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(server.raw(request).await.status, 200);
    let chapter = server.get(&part("a.xhtml")).await;
    assert_eq!(chapter.headers["content-type"], "text/plain; charset=utf-8");
    for reply in [chapter, server.get(&part("picture.svg")).await] {
        assert_eq!(reply.status, 200);
        let policy = reply.headers["content-security-policy"].to_str().unwrap().to_owned();
        assert!(policy.starts_with("sandbox; default-src 'none'"), "{policy}");
        assert_eq!(reply.headers["x-content-type-options"], "nosniff");
    }
    for missing in ["code.js", "nothing.xhtml", "..%2F..%2Fsecret.txt"] {
        server.get(&part(missing)).await.fails(404, "entry_not_found");
    }
}

#[tokio::test]
async fn reading_needs_access_to_the_library_but_no_download_permission() {
    let (server, library) = library().await;
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], true).await;
    let get = async |token: &str, path: String| server.send(Method::GET, &path, token, None).await;

    let words = edition(&server, "Words").await;
    let pictures = edition(&server, "Pictures").await;
    let paper = edition(&server, "Paper").await;
    let paths = [
        format!("/editions/{}/book", words["id"].as_str().unwrap()),
        format!("/editions/{}/book/resource?path=a.xhtml", words["id"].as_str().unwrap()),
        format!("/editions/{}/book/pages/1", pictures["id"].as_str().unwrap()),
        format!("/editions/{}/book/file", paper["id"].as_str().unwrap()),
    ];
    for path in paths {
        assert_eq!(get(&reader, path.clone()).await.status, 200, "{path}");
        get(&outsider, path.clone()).await.fails(404, "edition_not_found");
        get("", path).await.fails(401, "unauthorized");
    }
    // Taking the file itself still needs the permission.
    let file = paper["files"][0]["id"].as_str().unwrap();
    get(&reader, format!("/files/{file}/content")).await.fails(403, "forbidden");

    let pdf = format!("/api/v1/editions/{}/book/file", paper["id"].as_str().unwrap());
    let request = Request::get(pdf)
        .header("authorization", format!("Bearer {reader}"))
        .header("range", "bytes=0-3")
        .body(Body::empty())
        .unwrap();
    let part = server.raw(request).await;
    assert_eq!((part.status.as_u16(), part.bytes.as_slice()), (206, &b"%PDF"[..]));
    assert!(part.headers["content-disposition"].to_str().unwrap().starts_with("inline"));

    let audio = edition(&server, "Sound").await;
    let path = format!("/editions/{}/book", audio["id"].as_str().unwrap());
    server.get(&path).await.fails(422, "not_readable");
    let path = format!("/editions/{}/reading", audio["id"].as_str().unwrap());
    server.get(&path).await.fails(422, "not_an_ebook");
    let mobi = edition(&server, "Broken").await;
    let path = format!("/editions/{}/book", mobi["id"].as_str().unwrap());
    server.get(&path).await.fails(422, "unreadable_book");
}

#[tokio::test]
async fn the_place_read_follows_the_newest_action() {
    let (server, library) = library().await;
    let words = edition(&server, "Words").await;
    let path = format!("/editions/{}/reading", words["id"].as_str().unwrap());
    assert_eq!(server.get(&path).await.ok(), Value::Null);

    let at = |location: &str, fraction: f64, age_ms: i64| json!({ "location": location, "fraction": fraction, "age_ms": age_ms });
    server.put(&path, at("1:40", 0.6, 0)).await.ok();
    let back = server.put(&path, at("0:5", 0.1, 0)).await.ok();
    assert_eq!((&back["location"], &back["finished"]), (&json!("0:5"), &json!(false)));
    // A device that was offline reports late.
    assert_eq!(server.put(&path, at("1:99", 0.9, 3_600_000)).await.ok(), back);

    let started = server.works("progress=started&sort=listened&order=desc").await;
    assert_eq!(started[0]["progress"]["fraction"], 0.1);
    assert_eq!(started[0]["progress"]["edition_id"], words["id"]);
    assert_eq!(edition(&server, "Words").await["reading"], back);

    // Listening to another book afterwards puts that one first.
    let sound = edition(&server, "Sound").await;
    let heard = format!("/editions/{}/progress", sound["id"].as_str().unwrap());
    server.put(&heard, json!({ "position_ms": 500 })).await.ok();
    let started = server.works("progress=started&sort=listened&order=desc").await;
    assert_eq!((started.len(), &started[0]["title"]), (2, &sound_title(&started)));
    assert_eq!(started[0]["progress"]["fraction"], Value::Null);
    assert_eq!(started[1]["progress"]["fraction"], 0.1);

    assert_eq!(server.put(&path, at("1:200", 1.0, 0)).await.ok()["finished"], true);
    assert_eq!(server.works("progress=finished").await.len(), 1);

    for bad in [at("0:0", 1.5, 0), at("0:0", -0.1, 0), at("0:0", 0.1, -1), at(&"x".repeat(201), 0.1, 0)] {
        server.put(&path, bad).await.fails(422, "invalid_progress");
    }

    // Each person has their own.
    let reader = server.user("reader", &[&library], false).await;
    assert_eq!(server.send(Method::GET, &path, &reader, None).await.ok(), Value::Null);

    assert_eq!(server.delete(&path).await.status, 204);
    assert_eq!(server.get(&path).await.ok(), Value::Null);
    assert!(server.works("progress=finished").await.is_empty());
}

fn sound_title(started: &[Value]) -> Value {
    started.iter().find(|w| w["kinds"][0] == "audiobook").unwrap()["title"].clone()
}

#[tokio::test]
async fn an_fb2_is_read_the_same_way() {
    let server = Server::new().await;
    let book = r##"<?xml version="1.0" encoding="utf-8"?><FictionBook xmlns:l="http://www.w3.org/1999/xlink">
        <description><title-info><book-title>Embers</book-title></title-info></description>
        <body><section><title><p>One</p></title><p>Text<script>alert(1)</script></p></section>
        <section><title><p>Two</p></title><image l:href="#dot.png"/></section></body>
        <binary id="dot.png" content-type="image/png">iVBORw0KGgo=</binary></FictionBook>"##;
    std::fs::create_dir_all(server.media("lib/Embers")).unwrap();
    std::fs::write(server.media("lib/Embers/Embers.fb2"), book).unwrap();
    server.library("Books", "lib").await;

    let id = edition(&server, "Embers").await["id"].as_str().unwrap().to_owned();
    let outline = server.get(&format!("/editions/{id}/book")).await.ok();
    assert_eq!(outline["format"], "epub");
    assert_eq!(outline["chapters"][1]["path"], "section-1.xhtml");
    assert_eq!(outline["contents"][1], json!({ "title": "Two", "chapter": 1, "anchor": null, "depth": 0 }));

    let part = |name: &str| format!("/editions/{id}/book/resource?path={name}");
    let chapter = server.get(&part("section-0.xhtml")).await;
    assert_eq!(chapter.headers["content-type"], "text/plain; charset=utf-8");
    assert!(chapter.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    let text = String::from_utf8(chapter.bytes).unwrap();
    assert!(text.contains("Text") && !text.contains("<script"), "{text}");
    let picture = server.get(&part("image-0.png")).await;
    assert_eq!(picture.headers["content-type"], "image/png");
    for missing in ["section-9.xhtml", "Embers.fb2"] {
        server.get(&part(missing)).await.fails(404, "entry_not_found");
    }
}

#[tokio::test]
async fn kindle_books_are_read_the_same_way() {
    let server = Server::new().await;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../media/tests/fixtures");
    for name in ["old.mobi", "new.azw3"] {
        // A folder each, as two files of one book would be one edition's formats.
        let folder = server.media(&format!("lib/{name}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(fixtures.join(name), folder.join(name)).unwrap();
    }
    server.library("Books", "lib").await;

    let works = server.works("q=Harbour").await;
    let work = works[0]["id"].as_str().unwrap().to_owned();
    let editions = server.get(&format!("/works/{work}")).await.ok()["editions"].clone();
    let id = editions[0]["id"].as_str().unwrap();
    let outline = server.get(&format!("/editions/{id}/book")).await.ok();
    assert_eq!(outline["format"], "epub");
    assert_eq!(outline["contents"][2]["title"], "The Cafe");

    let part = |name: &str| format!("/editions/{id}/book/resource?path={name}");
    let chapter = server.get(&part(outline["chapters"][0]["path"].as_str().unwrap())).await;
    assert_eq!(chapter.headers["content-type"], "text/plain; charset=utf-8");
    assert!(chapter.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    let text = String::from_utf8(chapter.bytes).unwrap();
    let picture = text.split("src=\"").nth(1).unwrap().split('"').next().unwrap();
    let picture = server.get(&part(picture)).await;
    assert_eq!(picture.status, 200);
    assert!(picture.headers["content-type"].to_str().unwrap().starts_with("image/"));
    server.get(&part("part-99.html")).await.fails(404, "entry_not_found");
}

#[tokio::test]
async fn a_cbr_is_a_comic_like_any_other() {
    let server = Server::new().await;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../media/tests/fixtures");
    for name in ["rar4", "rar5", "locked"] {
        let folder = server.media(&format!("lib/{name}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(fixtures.join(format!("{name}.cbr")), folder.join(format!("{name}.cbr"))).unwrap();
    }
    server.library("Books", "lib").await;

    for name in ["rar4", "rar5"] {
        let comic = edition(&server, name).await;
        assert_eq!(comic["page_count"], 3, "{name}");
        assert_eq!(server.works(&format!("q={name}")).await[0]["cover"]["width"], 60);
        let id = comic["id"].as_str().unwrap();
        assert_eq!(server.get(&format!("/editions/{id}/book")).await.ok()["format"], "comic");
        let page = server.get(&format!("/editions/{id}/book/pages/3")).await;
        assert_eq!(
            (page.status.as_u16(), page.headers["content-type"].to_str().unwrap()),
            (200, "image/png")
        );
        assert_eq!(&page.bytes[16..20], 50_u32.to_be_bytes());
    }
    let locked = edition(&server, "locked").await;
    let path = format!("/editions/{}/book/pages/1", locked["id"].as_str().unwrap());
    server.get(&path).await.fails(422, "protected_book");
}

#[tokio::test]
async fn a_cb7_is_a_comic_and_a_broken_one_harms_nothing() {
    let server = Server::new().await;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../media/tests/fixtures");
    for (folder, name) in [("solid", "lzma2-solid"), ("locked", "locked")] {
        let to = server.media(&format!("lib/{folder}"));
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(fixtures.join(format!("{name}.cb7")), to.join(format!("{folder}.cb7"))).unwrap();
    }
    // The start of an archive that claims far more than the file holds.
    let broken = server.media("lib/broken");
    std::fs::create_dir_all(&broken).unwrap();
    let mut bytes = b"7z\xbc\xaf\x27\x1c\0\x04".to_vec();
    bytes.resize(64, 0xff);
    std::fs::write(broken.join("broken.cb7"), bytes).unwrap();
    server.library("Books", "lib").await;

    let comic = edition(&server, "solid").await;
    assert_eq!(comic["page_count"], 3);
    assert_eq!(server.works("q=solid").await[0]["cover"]["width"], 60);
    let id = comic["id"].as_str().unwrap();
    assert_eq!(server.get(&format!("/editions/{id}/book")).await.ok()["format"], "comic");
    let page = server.get(&format!("/editions/{id}/book/pages/3")).await;
    assert_eq!((page.status.as_u16(), page.headers["content-type"].to_str().unwrap()), (200, "image/png"));
    assert_eq!(&page.bytes[16..20], 50_u32.to_be_bytes());

    let locked = edition(&server, "locked").await;
    let path = format!("/editions/{}/book/pages/1", locked["id"].as_str().unwrap());
    server.get(&path).await.fails(422, "protected_book");
    // The server is still answering, with all three listed.
    assert_eq!(server.works("sort=title").await.len(), 3);
}

#[tokio::test]
async fn an_fb2_in_a_zip_is_a_book() {
    let server = Server::new().await;
    let book = r#"<?xml version="1.0" encoding="utf-8"?><FictionBook><description><title-info>
        <book-title>Tinder</book-title></title-info></description>
        <body><section><title><p>One</p></title><p>Text</p></section></body></FictionBook>"#;
    std::fs::create_dir_all(server.media("lib/Kindling")).unwrap();
    let zip = |name: &str, entry: &str| {
        let file = std::fs::File::create(server.media(&format!("lib/Kindling/{name}"))).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file(entry, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, book.as_bytes()).unwrap();
        zip.finish().unwrap();
    };
    zip("first.FB2.zip", "first.fb2");
    zip("second.fbz", "any name.fb2");
    // Any other ZIP is left alone, whatever it holds.
    zip("third.zip", "third.fb2");
    server.library("Books", "lib").await;

    let works = server.works("sort=title").await;
    assert_eq!(works.len(), 2, "{works:?}");
    for work in &works {
        assert_eq!(work["title"], "Tinder");
        let full = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        let edition = &full["editions"][0];
        let id = edition["id"].as_str().unwrap();
        assert_eq!(edition["files"][0]["format"], "fbz");
        let outline = server.get(&format!("/editions/{id}/book")).await.ok();
        assert_eq!(outline["contents"][0]["title"], "One");
        let chapter = server.get(&format!("/editions/{id}/book/resource?path=section-0.xhtml")).await;
        assert!(String::from_utf8_lossy(&chapter.bytes).contains("Text"));
        // Downloaded as it is kept.
        let file = edition["files"][0]["id"].as_str().unwrap();
        let download = server.get(&format!("/files/{file}/content")).await;
        assert_eq!(download.headers["content-type"], "application/x-zip-compressed-fb2");
        assert!(download.bytes.starts_with(b"PK"));
    }
}

/// A PDF with a title, an author and a number of pages.
fn titled_pdf(path: &Path, title: &str) {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [] /Count 7 >>".to_owned(),
        format!("<< /Title ({title}) /Author (Ada Quill) >>"),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let table = pdf.len();
    pdf += "xref\n0 4\n0000000000 65535 f \n";
    for offset in offsets {
        pdf += &format!("{offset:010} 00000 n \n");
    }
    pdf += &format!("trailer\n<< /Root 1 0 R /Info 3 0 R >>\nstartxref\n{table}\n%%EOF\n");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, pdf).unwrap();
}

#[tokio::test]
async fn a_pdf_says_what_it_is_unless_it_only_comes_with_a_book() {
    let server = Server::new().await;
    titled_pdf(&server.media("lib/scan0001/scan0001.pdf"), "The Long Tide");
    audio(&server.media("lib/Harbour/Harbour.mp3"), 2, &[]);
    titled_pdf(&server.media("lib/Harbour/maps.pdf"), "Map of the harbour");
    server.library("Books", "lib").await;

    let works = server.works("sort=title").await;
    let titles: Vec<_> = works.iter().map(|w| w["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Harbour", "The Long Tide"]);
    let tide = edition(&server, "Tide").await;
    assert_eq!(tide["page_count"], 7);
    let full = server.get(&format!("/works/{}", works[1]["id"].as_str().unwrap())).await.ok();
    assert_eq!(full["authors"][0]["name"], "Ada Quill", "{full}");
}
