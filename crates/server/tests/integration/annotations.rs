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
    std::fs::create_dir_all(server.media("lib/Paper")).unwrap();
    std::fs::write(server.media("lib/Paper/Paper.pdf"), "%PDF-1.4 Paper").unwrap();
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

/// A highlight on a page of a PDF, as the reader sends it.
fn on_page(page: i64, start: i64, quote: &str) -> Value {
    json!({
        "kind": "highlight",
        "colour": "green",
        "page": page,
        "anchor": {
            "chapter": page - 1, "chapter_path": "", "start": start,
            "end": start + quote.len() as i64, "quote": quote
        }
    })
}

#[tokio::test]
async fn a_pdf_page_takes_highlights_and_one_bookmark() {
    let (server, _) = library().await;
    let paper = annotations_of(&server, "Paper").await;
    let first = server.post(&paper, on_page(2, 0, "Words")).await.ok();
    assert_eq!((&first["page"], &first["colour"]), (&json!(2), &json!("green")));
    assert_eq!((&first["anchor"]["chapter"], &first["anchor"]["quote"]), (&json!(1), &json!("Words")));
    server.post(&paper, on_page(2, 10, "more")).await.ok();
    let mark = server.post(&paper, json!({ "kind": "bookmark", "page": 2 })).await.ok();
    assert_eq!(mark["anchor"], Value::Null);
    assert_eq!(server.post(&paper, json!({ "kind": "bookmark", "page": 2 })).await.ok()["id"], mark["id"]);
    assert_eq!(server.get(&paper).await.ok().as_array().unwrap().len(), 3);
    let text = server.get(&format!("{paper}/export?format=markdown")).await;
    assert!(String::from_utf8(text.bytes).unwrap().contains("## Highlight, page 2\n\n> Words"));

    // The place must be on the page it names, and a comic has no words to highlight.
    let mut wrong = on_page(2, 0, "Words");
    wrong["anchor"]["chapter"] = json!(0);
    server.post(&paper, wrong).await.fails(422, "invalid_annotation");
    let comic = annotations_of(&server, "Pictures").await;
    server.post(&comic, on_page(1, 0, "Words")).await.fails(422, "invalid_annotation");
}

const ID: &str = "0123456789abcdef0123456789abcdef";

#[tokio::test]
async fn sending_again_makes_no_second_one_and_never_undoes_a_removal() {
    let (server, library) = library().await;
    let all = annotations_of(&server, "Text").await;
    let mut new = highlight(0, 0, "One");
    new["id"] = json!(ID);
    let made = server.post(&all, new.clone()).await.ok();
    assert_eq!(made["id"], ID);
    assert_eq!(server.post(&all, new.clone()).await.ok(), made);
    // Another person can't take over an id, or learn whose it is.
    let other = server.user("other", &[&library], false).await;
    server.send(Method::POST, &all, &other, Some(new.clone())).await.fails(422, "invalid_annotation");

    assert_eq!(server.delete(&format!("{all}/{ID}")).await.status, 204);
    server.post(&all, new.clone()).await.fails(409, "annotation_removed");
    server.patch(&format!("{all}/{ID}"), json!({ "note": "late" })).await.fails(404, "annotation_not_found");

    // Removed before the request to make it arrived.
    let unsent = "f".repeat(32);
    server.delete(&format!("{all}/{unsent}")).await.fails(404, "annotation_not_found");
    new["id"] = json!(unsent);
    server.post(&all, new.clone()).await.fails(409, "annotation_removed");
    assert_eq!(server.get(&all).await.ok(), json!([]));

    new["id"] = json!("short");
    server.post(&all, new).await.fails(422, "invalid_annotation");
}

#[tokio::test]
async fn changes_made_apart_are_both_kept_and_a_removal_does_not_lose_them() {
    let (server, _) = library().await;
    let all = annotations_of(&server, "Text").await;
    let made = server.post(&all, highlight(0, 0, "One")).await.ok();
    let one = format!("{all}/{}", made["id"].as_str().unwrap());

    let here = server.patch(&one, json!({ "note": "From here", "base_note": "" })).await.ok();
    assert_eq!(here["note"], "From here");
    assert!(here["updated_at"].as_i64().unwrap() > made["updated_at"].as_i64().unwrap());
    // Written over the empty note, which is no longer there.
    let both = "From here\n\n---\n\nFrom there";
    let change = json!({ "note": "From there", "base_note": "", "colour": "pink" });
    let merged = server.patch(&one, change.clone()).await.ok();
    assert_eq!((&merged["note"], &merged["colour"]), (&json!(both), &json!("pink")));
    // The same request again adds nothing.
    assert_eq!(server.patch(&one, change).await.ok()["note"], both);
    // A change of colour alone says nothing about the note.
    let colour = json!({ "colour": "blue", "note": "x", "base_note": "x" });
    let now = server.patch(&one, colour).await.ok();
    assert_eq!(now["note"], both);

    // Removing what was changed elsewhere since it was seen is refused.
    let seen = made["updated_at"].as_i64().unwrap();
    server.delete(&format!("{one}?seen={seen}")).await.fails(409, "annotation_changed");
    let seen = now["updated_at"].as_i64().unwrap();
    assert_eq!(server.delete(&format!("{one}?seen={seen}")).await.status, 204);
}

#[tokio::test]
async fn a_page_bookmarked_on_two_devices_keeps_both_notes() {
    let (server, _) = library().await;
    let comic = annotations_of(&server, "Pictures").await;
    server.post(&comic, json!({ "kind": "bookmark", "page": 1, "note": "First" })).await.ok();
    let second = json!({ "id": ID, "kind": "bookmark", "page": 1, "note": "Second" });
    for _ in 0..2 {
        let kept = server.post(&comic, second.clone()).await.ok();
        assert_eq!(kept["note"], "First\n\n---\n\nSecond");
    }
}

#[tokio::test]
async fn everything_marked_is_listed_and_searched_within_what_one_may_see() {
    let (server, library) = library().await;
    let words = annotations_of(&server, "Text").await;
    let paper = annotations_of(&server, "Paper").await;
    let reader = server.user("reader", &[&library], false).await;
    let send =
        async |path: String, body: Value| server.send(Method::POST, &path, &reader, Some(body)).await.ok();
    let first = send(words.clone(), highlight(0, 0, "Élan vital")).await;
    let mut second = on_page(1, 0, "Words");
    second["note"] = json!("Ask about THIS");
    send(paper.clone(), second).await;
    send(paper, json!({ "kind": "bookmark", "page": 1 })).await;

    let list = async |query: &str| {
        server.send(Method::GET, &format!("/annotations?{query}"), &reader, None).await.ok()
    };
    let all = list("").await;
    assert_eq!((&all["total"], all["items"].as_array().unwrap().len()), (&json!(3), 3));
    let found = list("q=%C3%A9LAN").await;
    assert_eq!(found["total"], 1);
    assert_eq!(found["items"][0]["annotation"]["id"], first["id"]);
    assert_eq!(found["items"][0]["title"], "Text");
    assert!(found["items"][0]["work_id"].is_string());
    for (query, total) in [
        ("q=about+this", 1),
        ("q=paper", 2),
        ("q=nothing", 0),
        ("show=highlights", 2),
        ("show=notes", 1),
        ("show=bookmarks", 1),
        ("colour=green", 1),
        ("show=highlights&colour=yellow&q=vital", 1),
    ] {
        assert_eq!(list(query).await["total"], total, "{query}");
    }
    let page = list("limit=1&offset=2").await;
    assert_eq!((&page["total"], page["items"].as_array().unwrap().len()), (&json!(3), 1));

    // Only one's own, and only while the library is one's to see.
    assert_eq!(server.get("/annotations").await.ok()["total"], 0);
    server.send(Method::GET, "/annotations", "", None).await.fails(401, "unauthorized");
    let users = server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap();
    let account = format!("/users/{}", user["id"].as_str().unwrap());
    server.patch(&account, json!({ "library_ids": [] })).await.ok();
    let reader = server.login("reader", "correct horse battery").await.ok();
    let token = reader["access_token"].as_str().unwrap();
    let hidden = server.send(Method::GET, "/annotations", token, None).await.ok();
    assert_eq!(hidden, json!({ "items": [], "total": 0 }));
}
