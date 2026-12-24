use axum::http::Method;
use serde_json::{Value, json};

use crate::reading::readable_epub;
use crate::support::{Server, audio, png};

fn comic(path: &std::path::Path) {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for name in ["1.png", "2.png"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&png(20, 30)).unwrap();
    }
    zip.finish().unwrap();
}

async fn annotations_of(server: &Server, title: &str) -> String {
    let id = server.works(&format!("q={title}")).await[0]["id"].as_str().unwrap().to_owned();
    let work = server.get(&format!("/works/{id}")).await.ok();
    format!("/editions/{}/annotations", work["editions"][0]["id"].as_str().unwrap())
}

async fn library() -> (Server, String) {
    let server = Server::new().await;
    readable_epub(&server.media("lib/Words/Words.epub"));
    comic(&server.media("lib/Pictures/Pictures.cbz"));
    audio(&server.media("lib/Sound/Sound.mp3"), 2, &[]);
    let library = server.library("Books", "lib").await;
    (server, library)
}

fn highlight(chapter: i64, start: i64, quote: &str) -> Value {
    json!({
        "kind": "highlight",
        "colour": "yellow",
        "anchor": {
            "chapter": chapter, "chapter_path": "a.xhtml", "start": start,
            "end": start + quote.len() as i64, "quote": quote, "heading": "One"
        }
    })
}

#[tokio::test]
async fn highlights_and_notes_are_private_and_follow_library_access() {
    let (server, library) = library().await;
    let reader = server.user("reader", &[&library], false).await;
    let other = server.user("other", &[&library], false).await;
    let outsider = server.user("outsider", &[], true).await;
    let all = annotations_of(&server, "Text").await;
    let send = async |method: Method, path: String, token: &str, body: Option<Value>| {
        server.send(method, &path, token, body).await
    };

    let later = send(Method::POST, all.clone(), &reader, Some(highlight(1, 2, "later"))).await.ok();
    let first = send(Method::POST, all.clone(), &reader, Some(highlight(0, 0, "One"))).await.ok();
    assert_eq!(
        (&first["colour"], &first["note"], &first["page"]),
        (&json!("yellow"), &json!(""), &Value::Null)
    );
    let one = format!("{all}/{}", first["id"].as_str().unwrap());
    let changed =
        send(Method::PATCH, one.clone(), &reader, Some(json!({ "note": " Mine. ", "colour": "blue" })))
            .await
            .ok();
    assert_eq!((&changed["note"], &changed["colour"]), (&json!("Mine."), &json!("blue")));
    assert_eq!(changed["anchor"]["quote"], "One");
    // In the order of the book, not of making.
    let list = send(Method::GET, all.clone(), &reader, None).await.ok();
    assert_eq!([&list[0]["id"], &list[1]["id"]], [&first["id"], &later["id"]]);

    // Nobody else's to see, change, remove or export: not another reader's, not an administrator's.
    assert_eq!(send(Method::GET, all.clone(), &other, None).await.ok(), json!([]));
    assert_eq!(server.get(&all).await.ok(), json!([]));
    for token in [&other, &server.admin] {
        send(Method::PATCH, one.clone(), token, Some(json!({ "note": "theirs" })))
            .await
            .fails(404, "annotation_not_found");
        send(Method::DELETE, one.clone(), token, None).await.fails(404, "annotation_not_found");
        let file = send(Method::GET, format!("{all}/export?format=markdown"), token, None).await;
        assert!(!String::from_utf8(file.bytes).unwrap().contains("Mine"));
    }
    // Without the library there is no book, whatever the download permission says.
    for (method, path, body) in [
        (Method::GET, all.clone(), None),
        (Method::POST, all.clone(), Some(highlight(0, 0, "One"))),
        (Method::PATCH, one.clone(), Some(json!({ "note": "x" }))),
        (Method::DELETE, one.clone(), None),
        (Method::GET, format!("{all}/export?format=json"), None),
    ] {
        send(method.clone(), path.clone(), &outsider, body.clone()).await.fails(404, "edition_not_found");
        send(method, path, "", body).await.fails(401, "unauthorized");
    }

    // Losing access hides them; getting it back shows them again.
    let users = server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap();
    let account = format!("/users/{}", user["id"].as_str().unwrap());
    server.patch(&account, json!({ "library_ids": [] })).await.ok();
    send(Method::GET, all.clone(), &reader, None).await.fails(404, "edition_not_found");
    server.patch(&account, json!({ "library_ids": [library] })).await.ok();
    let reader = server.login("reader", "correct horse battery").await;
    let reader = reader.ok()["access_token"].as_str().map(ToOwned::to_owned);
    if let Some(reader) = reader {
        assert_eq!(send(Method::GET, all.clone(), &reader, None).await.ok().as_array().unwrap().len(), 2);
        assert_eq!(send(Method::DELETE, one.clone(), &reader, None).await.status, 204);
        assert_eq!(send(Method::GET, all, &reader, None).await.ok().as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn only_sensible_marks_are_kept() {
    let (server, _) = library().await;
    let words = annotations_of(&server, "Text").await;
    let pictures = annotations_of(&server, "Pictures").await;

    let page = |page: i64| json!({ "kind": "bookmark", "page": page, "note": "here" });
    let first = server.post(&pictures, page(2)).await.ok();
    // A page is bookmarked once.
    assert_eq!(server.post(&pictures, page(2)).await.ok(), first);
    server.post(&pictures, page(1)).await.ok();
    assert_eq!(server.get(&pictures).await.ok()[0]["page"], 1);
    let one = format!("{pictures}/{}", first["id"].as_str().unwrap());
    server.patch(&one, json!({ "colour": "green" })).await.fails(422, "invalid_annotation");

    // An empty stretch is a fine bookmark in running text, and no highlight.
    let mut place = highlight(0, 4, "");
    server.post(&words, place.clone()).await.fails(422, "invalid_annotation");
    place["kind"] = json!("bookmark");
    server.post(&words, place.clone()).await.fails(422, "invalid_annotation");
    place.as_object_mut().unwrap().remove("colour");
    server.post(&words, place).await.ok();

    for (path, bad) in [
        (&words, page(1)),
        (&words, highlight(-1, 0, "a")),
        (&words, highlight(0, 0, &"x".repeat(2001))),
        (&words, json!({ "kind": "highlight", "colour": "yellow" })),
        (&pictures, page(0)),
        (&pictures, highlight(0, 0, "a")),
        (&pictures, json!({ "kind": "bookmark", "page": 1, "note": "n".repeat(10_001) })),
    ] {
        server.post(path, bad).await.fails(422, "invalid_annotation");
    }
    let sound = annotations_of(&server, "Sound").await;
    server.get(&sound).await.fails(422, "not_readable");
    server.post(&sound, page(1)).await.fails(422, "not_readable");
}

#[tokio::test]
async fn they_export_as_text_that_cannot_call_out() {
    let (server, _) = library().await;
    let all = annotations_of(&server, "Text").await;
    let mut mark = highlight(0, 0, "![x](http://tracker.invalid/p) <img src=y>");
    mark["note"] = json!("My *own* note");
    server.post(&all, mark).await.ok();

    let file = server.get(&format!("{all}/export?format=markdown")).await;
    assert_eq!(file.status, 200);
    assert_eq!(file.headers["content-type"], "text/markdown; charset=utf-8");
    assert!(file.headers["content-disposition"].to_str().unwrap().starts_with("attachment"));
    let text = String::from_utf8(file.bytes).unwrap();
    assert!(text.starts_with("# Text\n\n## Highlight, One\n"), "{text}");
    let bare = text.replace("\\<", "");
    assert!(!bare.contains("![x]") && !bare.contains("<img") && text.contains("My *own* note"), "{text}");

    let json = server.get(&format!("{all}/export?format=json")).await;
    assert_eq!(json.headers["content-type"], "application/json");
    let json: Value = serde_json::from_slice(&json.bytes).unwrap();
    assert_eq!((&json["title"], &json["annotations"][0]["note"]), (&json!("Text"), &json!("My *own* note")));
}

#[tokio::test]
async fn they_stay_with_a_book_that_moves() {
    let (server, library) = library().await;
    let all = annotations_of(&server, "Text").await;
    server.post(&all, highlight(0, 0, "One")).await.ok();
    std::fs::create_dir_all(server.media("lib/Shelf")).unwrap();
    std::fs::rename(server.media("lib/Words"), server.media("lib/Shelf/Words")).unwrap();
    server.scan(&library).await;
    assert_eq!(annotations_of(&server, "Text").await, all);
    assert_eq!(server.get(&all).await.ok()[0]["anchor"]["quote"], "One");
}
