//! Read-along: the times of a media overlay, and the recordings they are for.

use std::io::Write;
use std::path::Path;

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};
use zip::CompressionMethod;

use crate::support::{PASSWORD, Reply, Server};

/// A recording long enough to be given out in more than one piece when it is compressed.
fn recording() -> Vec<u8> {
    (0..5_000_000_u32).map(|i| (i % 251) as u8).collect()
}

/// Two chapters, the first read aloud from two recordings: one stored as it is, one compressed.
fn narrated_epub(path: &Path) {
    let opf = "<package><metadata><dc:title>Aloud</dc:title></metadata><manifest>\
        <item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\" media-overlay=\"o\"/>\
        <item id=\"b\" href=\"b.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"o\" href=\"a.smil\" media-type=\"application/smil+xml\"/>\
        </manifest><spine><itemref idref=\"a\"/><itemref idref=\"b\"/></spine></package>";
    let container = "<container><rootfiles><rootfile full-path=\"b.opf\"/></rootfiles></container>";
    let smil = "<smil xmlns=\"http://www.w3.org/ns/SMIL\"><body>\
        <par><text src=\"a.xhtml#s1\"/><audio src=\"audio/one.mp3\" clipBegin=\"0s\" clipEnd=\"1.5s\"/></par>\
        <par><text src=\"a.xhtml#s2\"/><audio src=\"audio/two.mp3\" clipBegin=\"0:00:02\"/></par>\
        </body></smil>";
    let audio = recording();
    let files: [(&str, &[u8], CompressionMethod); 7] = [
        ("META-INF/container.xml", container.as_bytes(), CompressionMethod::Deflated),
        ("b.opf", opf.as_bytes(), CompressionMethod::Deflated),
        (
            "a.xhtml",
            b"<html><body><p id=\"s1\">One.</p><p id=\"s2\">Two.</p></body></html>",
            CompressionMethod::Deflated,
        ),
        ("b.xhtml", b"<html><body><p>Quiet.</p></body></html>", CompressionMethod::Deflated),
        ("a.smil", smil.as_bytes(), CompressionMethod::Deflated),
        ("audio/one.mp3", &audio, CompressionMethod::Stored),
        ("audio/two.mp3", &audio, CompressionMethod::Deflated),
    ];
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, data, method) in files {
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

async fn library() -> (Server, String, String) {
    let server = Server::new().await;
    narrated_epub(&server.media("lib/Aloud/Aloud.epub"));
    let library = server.library("Books", "lib").await;
    let id = server.works("q=Aloud").await[0]["id"].as_str().unwrap().to_owned();
    let work = server.get(&format!("/works/{id}")).await.ok();
    (server, library, work["editions"][0]["id"].as_str().unwrap().to_owned())
}

async fn part(server: &Server, id: &str, name: &str, token: &str, headers: &[(&str, &str)]) -> Reply {
    let mut request = Request::get(format!("/api/v1/editions/{id}/book/audio?path={name}"))
        .header("authorization", format!("Bearer {token}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

#[tokio::test]
async fn a_narrated_chapter_says_when_each_part_is_read() {
    let (server, _, id) = library().await;
    let book = server.get(&format!("/editions/{id}/book")).await.ok();
    assert_eq!(book["chapters"][0]["narrated"], true);
    assert_eq!(book["chapters"][1]["narrated"], false);

    let told = server.get(&format!("/editions/{id}/book/narration?path=a.xhtml")).await.ok();
    assert_eq!(
        told["clips"],
        json!([
            { "anchor": "s1", "audio": "audio/one.mp3", "start_ms": 0, "end_ms": 1500 },
            { "anchor": "s2", "audio": "audio/two.mp3", "start_ms": 2000, "end_ms": Value::Null },
        ])
    );
    for chapter in ["b.xhtml", "nothing.xhtml", "..%2Fa.xhtml"] {
        let told = server.get(&format!("/editions/{id}/book/narration?path={chapter}")).await.ok();
        assert_eq!(told["clips"], json!([]), "{chapter}");
    }
}

#[tokio::test]
async fn recordings_are_sent_in_parts_and_nothing_else_is() {
    let (server, _, id) = library().await;
    let audio = recording();
    let token = server.admin.clone();
    for name in ["audio%2Fone.mp3", "audio%2Ftwo.mp3"] {
        let whole = part(&server, &id, name, &token, &[]).await;
        assert_eq!((whole.status.as_u16(), whole.bytes.len()), (200, audio.len()), "{name}");
        assert_eq!(whole.bytes, audio, "{name}");
        assert_eq!(whole.headers["content-type"], "audio/mpeg");
        assert_eq!(whole.headers["accept-ranges"], "bytes");
        assert_eq!(whole.headers["x-content-type-options"], "nosniff");
        assert!(whole.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));

        let some = part(&server, &id, name, &token, &[("range", "bytes=1000-1999")]).await;
        assert_eq!(some.status.as_u16(), 206, "{name}");
        assert_eq!(some.headers["content-range"], format!("bytes 1000-1999/{}", audio.len()));
        assert_eq!(some.bytes, &audio[1000..2000]);

        let beyond = part(&server, &id, name, &token, &[("range", "bytes=99999999-")]).await;
        assert_eq!(beyond.status.as_u16(), 416);
        // Another version of the file is not spliced onto this one.
        let stale = [("range", "bytes=0-9"), ("if-range", "\"old\"")];
        assert_eq!(part(&server, &id, name, &token, &stale).await.status.as_u16(), 200);
    }

    // A compressed recording is unpacked a window at a time; what is said is what is sent.
    let open = part(&server, &id, "audio%2Ftwo.mp3", &token, &[("range", "bytes=1000-")]).await;
    let end = 1000 + 2 * 1024 * 1024;
    assert_eq!(open.headers["content-range"], format!("bytes 1000-{}/{}", end - 1, audio.len()));
    assert_eq!(open.bytes, &audio[1000..end]);
    // A stored one is sent from the file, so all that was asked for.
    let open = part(&server, &id, "audio%2Fone.mp3", &token, &[("range", "bytes=1000-")]).await;
    assert_eq!(open.bytes, &audio[1000..]);

    for name in ["audio%2Fnone.mp3", "a.xhtml", "b.opf", "..%2F..%2Fsecret.mp3", "%2Fetc%2Fpasswd.mp3"] {
        part(&server, &id, name, &token, &[]).await.fails(404, "entry_not_found");
    }
}

#[tokio::test]
async fn narration_follows_the_rules_for_reading_and_for_streams() {
    let (server, library, id) = library().await;
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], true).await;
    let narration = format!("/editions/{id}/book/narration?path=a.xhtml");
    let name = "audio%2Fone.mp3";

    // Reading needs no download permission, and neither does hearing it read.
    assert_eq!(server.send(Method::GET, &narration, &reader, None).await.status, 200);
    assert_eq!(part(&server, &id, name, &reader, &[]).await.status, 200);
    server.send(Method::GET, &narration, &outsider, None).await.fails(404, "edition_not_found");
    part(&server, &id, name, &outsider, &[]).await.fails(404, "edition_not_found");
    part(&server, &id, name, "", &[]).await.fails(401, "unauthorized");

    // Its audio takes one of the account's places.
    let users = server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap();
    server.patch(&format!("/users/{}", user["id"].as_str().unwrap()), json!({ "max_streams": 1 })).await.ok();
    assert_eq!(part(&server, &id, name, &reader, &[]).await.status, 200);
    let second = server.login("reader", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    part(&server, &id, name, &second, &[]).await.fails(409, "stream_limit");
}
