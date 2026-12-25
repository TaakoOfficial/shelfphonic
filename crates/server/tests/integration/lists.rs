use axum::http::Method;
use serde_json::{Value, json};
use shelfphonic_server::db;

use super::support::{PASSWORD, Server, audio, epub};

/// Two audiobooks, the first with an ebook beside it.
async fn shelf() -> (Server, String, [String; 2], String) {
    let server = Server::new().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 1, &[]);
    epub(&server.media("lib/Ann Author/One/One.epub"), "One", "Ann Author");
    audio(&server.media("lib/Ann Author/Two/1.mp3"), 1, &[]);
    let library = server.library("Books", "lib").await;
    let mut audiobooks = Vec::new();
    let mut ebook = String::new();
    for work in server.works("sort=title").await {
        let full = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        for edition in full["editions"].as_array().unwrap() {
            let id = edition["id"].as_str().unwrap().to_owned();
            if edition["kind"] == "audiobook" { audiobooks.push(id) } else { ebook = id }
        }
    }
    let audiobooks = audiobooks.try_into().unwrap();
    (server, library, audiobooks, ebook)
}

fn entries(list: &Value) -> Vec<&str> {
    list["edition_ids"].as_array().unwrap().iter().map(|id| id.as_str().unwrap()).collect()
}

fn path(list: &Value) -> String {
    format!("/lists/{}", list["id"].as_str().unwrap())
}

#[tokio::test]
async fn everyone_sees_a_collection_and_editors_change_it() {
    let (server, library, [one, two], ebook) = shelf().await;
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], false).await;

    let new = json!({ "kind": "collection", "library_id": library, "name": "  Winter  ",
                      "edition_ids": [two, ebook, one] });
    server.send(Method::POST, "/lists", &reader, Some(new.clone())).await.fails(403, "forbidden");
    let list = server.post("/lists", new).await.ok();
    assert_eq!(list["name"], "Winter");
    // The ebook stands for its audiobook, so that book is in once.
    assert_eq!(entries(&list), [two.as_str(), one.as_str()]);
    assert_eq!(list["entries"][0]["work"]["title"], "Two");

    let seen = server.send(Method::GET, &path(&list), &reader, None).await.ok();
    assert_eq!(entries(&seen), entries(&list));
    for (method, body) in [(Method::PATCH, Some(json!({ "name": "Mine" }))), (Method::DELETE, None)] {
        server.send(method, &path(&list), &reader, body).await.fails(403, "forbidden");
    }
    server.send(Method::GET, &path(&list), &outsider, None).await.fails(404, "list_not_found");
    assert_eq!(server.send(Method::GET, "/lists", &outsider, None).await.ok(), json!([]));

    let change = json!({ "name": "Summer", "description": " Warm ", "edition_ids": [one, two] });
    let changed = server.patch(&path(&list), change).await.ok();
    assert_eq!((&changed["name"], &changed["description"]), (&json!("Summer"), &json!("Warm")));
    assert_eq!(entries(&changed), [one.as_str(), two.as_str()]);
    let changed = server.patch(&path(&list), json!({ "description": "" })).await.ok();
    assert_eq!((&changed["name"], &changed["description"]), (&json!("Summer"), &Value::Null));

    let fewer = server.delete(&format!("{}/items/{one}", path(&list))).await.ok();
    assert_eq!(entries(&fewer), [two.as_str()]);
    let items = format!("{}/items", path(&list));
    let more = server.post(&items, json!({ "edition_ids": [two, one] })).await.ok();
    assert_eq!(entries(&more), [two.as_str(), one.as_str()]);
    server.post(&items, json!({ "edition_ids": ["nothing"] })).await.fails(422, "edition_not_found");
    server.patch(&path(&list), json!({ "name": "  " })).await.fails(422, "invalid_name");

    assert_eq!(server.delete(&path(&list)).await.status, 204);
    server.get(&path(&list)).await.fails(404, "list_not_found");
    assert_eq!(server.works("").await.len(), 2);
}

#[tokio::test]
async fn a_playlist_is_its_owners_alone() {
    let (server, library, [one, _], _) = shelf().await;
    server.library("Other", "other").await;
    let reader = server.user("reader", &[&library], false).await;
    let new = json!({ "kind": "playlist", "library_id": library, "name": "Commute", "edition_ids": [one] });
    let list = server.send(Method::POST, "/lists", &reader, Some(new)).await.ok();

    // Not even an administrator sees it.
    server.get(&path(&list)).await.fails(404, "list_not_found");
    server.delete(&path(&list)).await.fails(404, "list_not_found");
    assert_eq!(server.get("/lists").await.ok(), json!([]));
    let mine = server.send(Method::GET, "/lists?kind=playlist", &reader, None).await.ok();
    assert_eq!(mine[0]["name"], "Commute");
    assert_eq!(server.send(Method::GET, "/lists?kind=collection", &reader, None).await.ok(), json!([]));

    // A list stays in one library, and only in one its owner can see.
    let libraries = server.get("/libraries").await.ok();
    let other = libraries.as_array().unwrap().iter().find(|l| l["name"] == "Other").unwrap()["id"].clone();
    let new = json!({ "kind": "playlist", "library_id": other, "name": "No" });
    server.send(Method::POST, "/lists", &reader, Some(new)).await.fails(404, "library_not_found");
    let new = json!({ "kind": "playlist", "library_id": other, "name": "No", "edition_ids": [one] });
    server.post("/lists", new).await.fails(422, "edition_not_found");

    // It goes with its library.
    assert!(server.delete(&format!("/libraries/{library}")).await.status.is_success());
    assert_eq!(server.send(Method::GET, "/lists", &reader, None).await.ok(), json!([]));
    let left: i64 =
        db::query_scalar("SELECT COUNT(*) FROM list_items").fetch_one(&server.inner.db.write).await.unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn apps_keep_collections_and_playlists() {
    let (server, library, [one, two], _) = shelf().await;
    server.user("reader", &[&library], false).await;
    let token = server.login("reader", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let admin = server.admin.clone();
    let call = async |method: Method, path: String, token: &str, body: Option<Value>| {
        server.app(method, &path, token, body).await
    };

    let body = json!({ "libraryId": library, "name": "Set", "books": [one] });
    let refused = call(Method::POST, "/api/collections".into(), &token, Some(body.clone())).await;
    assert_eq!(refused.status.as_u16(), 403);
    let empty = json!({ "libraryId": library, "name": "Set", "books": [] });
    assert_eq!(call(Method::POST, "/api/collections".into(), &admin, Some(empty)).await.status.as_u16(), 400);
    let set = call(Method::POST, "/api/collections".into(), &admin, Some(body)).await.ok();
    assert_eq!(set["books"][0]["id"], one.as_str());
    assert!(set["books"][0]["media"]["audioFiles"].is_array(), "books come in full");
    let set_id = set["id"].as_str().unwrap();

    let book = |id: &str| Some(json!({ "id": id }));
    let added = call(Method::POST, format!("/api/collections/{set_id}/book"), &admin, book(&two)).await.ok();
    assert_eq!(added["books"].as_array().unwrap().len(), 2);
    let again = call(Method::POST, format!("/api/collections/{set_id}/book"), &admin, book(&two)).await;
    assert_eq!(again.status.as_u16(), 400);
    let page = call(Method::GET, format!("/api/libraries/{library}/collections?minified=1"), &token, None)
        .await
        .ok();
    assert_eq!((&page["total"], &page["results"][0]["name"]), (&json!(1), &json!("Set")));
    let all = call(Method::GET, "/api/collections".into(), &token, None).await.ok();
    assert_eq!(all["collections"][0]["id"], set_id);

    let copy = call(Method::POST, format!("/api/playlists/collection/{set_id}"), &token, None).await.ok();
    assert_eq!(copy["items"].as_array().unwrap().len(), 2);
    assert_eq!(copy["items"][0]["libraryItem"]["id"], one.as_str());
    let id = copy["id"].as_str().unwrap();
    let theirs = call(Method::GET, format!("/api/playlists/{id}"), &admin, None).await;
    assert_eq!(theirs.status.as_u16(), 404);
    let crossed = call(Method::GET, format!("/api/collections/{id}"), &token, None).await;
    assert_eq!(crossed.status.as_u16(), 404);
    let page = call(Method::GET, format!("/api/libraries/{library}/playlists"), &token, None).await.ok();
    assert_eq!(page["results"][0]["items"][1]["libraryItemId"], two.as_str());

    let renamed = json!({ "name": "Order", "items": [{ "libraryItemId": two }, { "libraryItemId": one }] });
    let changed = call(Method::PATCH, format!("/api/playlists/{id}"), &token, Some(renamed)).await.ok();
    assert_eq!((&changed["name"], &changed["items"][0]["libraryItemId"]), (&json!("Order"), &json!(two)));

    let left = call(Method::DELETE, format!("/api/playlists/{id}/item/{two}"), &token, None).await.ok();
    assert_eq!(left["items"].as_array().unwrap().len(), 1);
    let batch = json!({ "items": [{ "libraryItemId": one }] });
    let gone =
        call(Method::POST, format!("/api/playlists/{id}/batch/remove"), &token, Some(batch)).await.ok();
    assert_eq!(gone["items"], json!([]));
    let after = call(Method::GET, format!("/api/playlists/{id}"), &token, None).await;
    assert_eq!(after.status.as_u16(), 404, "an emptied playlist is gone");

    let done = call(Method::DELETE, format!("/api/collections/{set_id}"), &admin, None).await;
    assert_eq!((done.status.as_u16(), done.bytes.as_slice()), (200, b"OK".as_slice()));
}
