use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Value, json};
use shelfphonic_server::db;

use crate::support::{PASSWORD, Reply, Server, audio, epub};

async fn fetch(server: &Server, path: &str, authorization: Option<String>) -> Reply {
    let mut request = Request::builder().method(Method::GET).uri(path);
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

fn basic(username: &str, password: &str) -> Option<String> {
    Some(format!("Basic {}", STANDARD.encode(format!("{username}:{password}"))))
}

async fn create(server: &Server, token: &str, name: &str) -> Value {
    let body = json!({ "name": name, "current_password": PASSWORD });
    server.send(Method::POST, "/auth/app-passwords", token, Some(body)).await.ok()
}

/// A well-formed document, as its text and the attributes of every link.
#[track_caller]
fn parse(reply: &Reply) -> (String, Vec<(String, String, String)>) {
    let text = String::from_utf8(reply.bytes.clone()).unwrap();
    assert_eq!(reply.status, StatusCode::OK, "{text}");
    let mut reader = Reader::from_str(&text);
    let mut links = Vec::new();
    let mut open = 0;
    loop {
        match reader.read_event().unwrap_or_else(|e| panic!("bad XML, {e}: {text}")) {
            Event::Start(_) => open += 1,
            Event::End(_) => open -= 1,
            Event::Empty(tag) if tag.name().as_ref() == "link" => {
                let mut values = [String::new(), String::new(), String::new()];
                for attribute in tag.attributes() {
                    let attribute = attribute.unwrap();
                    let value = quick_xml::escape::unescape(&attribute.value).unwrap().into_owned();
                    match attribute.key.as_ref() {
                        "rel" => values[0] = value,
                        "href" => values[1] = value,
                        "type" => values[2] = value,
                        _ => {}
                    }
                }
                let [rel, href, kind] = values;
                links.push((rel, href, kind));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(open, 0, "{text}");
    (text, links)
}

fn hrefs<'a>(links: &'a [(String, String, String)], rel: &str) -> Vec<&'a str> {
    links.iter().filter(|l| l.0 == rel).map(|l| l.1.as_str()).collect()
}

const ACQUIRE: &str = "http://opds-spec.org/acquisition";

#[tokio::test]
async fn an_app_browses_searches_and_downloads() {
    let server = Server::new().await;
    epub(&server.media("books/a.epub"), "Ash &amp; Ember", "Ann Lee");
    std::fs::write(server.media("books/a.pdf"), b"%PDF-1.4 a").unwrap();
    // Audio alone is nothing a reading app can use.
    audio(&server.media("books/Talk.mp3"), 1, &[("album", "Spoken Only")]);
    let library = server.library("Shelf <1>", "books").await;
    let secret = create(&server, &server.admin, "Reader").await;
    let auth = || basic("ADMIN", secret["password"].as_str().unwrap());
    let get = async |path: String| fetch(&server, &path, auth()).await;

    let reply = get("/opds".into()).await;
    assert_eq!(
        reply.headers["content-type"],
        "application/atom+xml;profile=opds-catalog;kind=navigation;charset=utf-8"
    );
    assert_eq!(reply.headers["cache-control"], "private, no-store");
    let (_, links) = parse(&reply);
    assert!(hrefs(&links, "subsection").contains(&"/opds/authors"));
    assert_eq!(hrefs(&links, "http://opds-spec.org/sort/new"), ["/opds/recent"]);
    assert_eq!(hrefs(&links, "search"), ["/opds/search.xml"]);

    let (text, links) = parse(&get("/opds/search.xml".into()).await);
    assert!(text.contains("template=\"/opds/books?q={searchTerms}\""), "{text}");
    assert!(links.is_empty());

    for path in ["/opds/recent", "/opds/books", "/opds/books?q=ash", "/opds/books?q=ann+lee"] {
        let (text, links) = parse(&get(path.into()).await);
        assert!(text.contains("<title>Ash &amp; Ember</title>"), "{path}: {text}");
        assert!(text.contains("<name>Ann Lee</name>"), "{text}");
        assert!(text.contains("<dc:identifier>urn:isbn:9780306406157</dc:identifier>"), "{text}");
        assert!(text.contains("<opensearch:totalResults>1</opensearch:totalResults>"), "{text}");
        assert!(!text.contains("Spoken Only"), "{text}");
        assert_eq!(hrefs(&links, ACQUIRE).len(), 2, "one per format: {text}");
        assert!(links.iter().any(|l| l.0 == ACQUIRE && l.2 == "application/epub+zip"));
    }
    let (text, _) = parse(&get("/opds/books?q=nothing-like-it".into()).await);
    assert!(!text.contains("<entry>"), "{text}");

    let (_, links) = parse(&get("/opds/books".into()).await);
    let (rel, href, kind) = links.iter().find(|l| l.0 == ACQUIRE && l.2 == "application/epub+zip").unwrap();
    assert_eq!((rel.as_str(), kind.as_str()), (ACQUIRE, "application/epub+zip"));
    let file = get(href.clone()).await;
    assert_eq!(file.status, StatusCode::OK);
    assert!(file.headers["content-disposition"].to_str().unwrap().starts_with("attachment;"));
    assert_eq!(file.bytes, std::fs::read(server.media("books/a.epub")).unwrap());

    for image in hrefs(&links, "http://opds-spec.org/image")
        .into_iter()
        .chain(hrefs(&links, "http://opds-spec.org/image/thumbnail"))
    {
        let cover = get(image.to_owned()).await;
        assert_eq!(cover.headers["content-type"], "image/jpeg", "{image}");
    }

    let (text, links) = parse(&get("/opds/authors".into()).await);
    assert!(text.contains("Ann Lee") && !text.contains(ACQUIRE), "{text}");
    let by_author = links.iter().find(|l| l.1.starts_with("/opds/books?author=")).unwrap();
    assert!(by_author.2.ends_with("kind=acquisition"));
    assert!(parse(&get(by_author.1.clone()).await).0.contains("Ash &amp; Ember"));

    let (text, links) = parse(&get("/opds/libraries".into()).await);
    assert!(text.contains("Shelf &lt;1&gt;"), "{text}");
    assert!(hrefs(&links, "subsection").contains(&format!("/opds/libraries/{library}").as_str()));
    let (_, links) = parse(&get(format!("/opds/libraries/{library}")).await);
    for (_, href, _) in links.iter().filter(|l| l.1.contains("library=")) {
        parse(&get(href.clone()).await);
    }

    assert_eq!(get("/opds/nothing".into()).await.status, StatusCode::NOT_FOUND);
    // Audio is not offered here, even to someone who may download it elsewhere.
    let talk = server.works("q=spoken").await[0]["id"].as_str().unwrap().to_owned();
    let talk = server.get(&format!("/works/{talk}")).await.ok();
    let audio_file = talk["editions"][0]["files"][0]["id"].as_str().unwrap();
    assert_eq!(get(format!("/opds/files/{audio_file}")).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn series_are_in_order_and_long_lists_have_pages() {
    let server = Server::new().await;
    for n in 0..53 {
        epub(&server.media(&format!("books/{n:02}.epub")), &format!("Book {n:02}"), "Ann");
    }
    server.library("Books", "books").await;
    let secret = create(&server, &server.admin, "Reader").await;
    let auth = || basic("admin", secret["password"].as_str().unwrap());

    let (first, links) = parse(&fetch(&server, "/opds/books", auth()).await);
    assert_eq!(first.matches("<entry>").count(), 50);
    assert!(first.contains("<opensearch:totalResults>53</opensearch:totalResults>"));
    assert_eq!(hrefs(&links, "next"), ["/opds/books?page=2"]);
    assert!(hrefs(&links, "previous").is_empty());
    let (second, links) = parse(&fetch(&server, "/opds/books?page=2", auth()).await);
    assert_eq!(second.matches("<entry>").count(), 3);
    assert_eq!(hrefs(&links, "previous"), ["/opds/books"]);
    assert!(hrefs(&links, "next").is_empty());
    assert!(second.contains("<opensearch:startIndex>51</opensearch:startIndex>"));

    let works = server.works("sort=title&page_size=2").await;
    for (work, number) in works.iter().zip(["2", "1"]) {
        let path = format!("/works/{}", work["id"].as_str().unwrap());
        let change = json!({ "series": [{ "name": "Pair", "sequence": number }] });
        server.patch(&path, change).await.ok();
    }
    let (text, links) = parse(&fetch(&server, "/opds/series", auth()).await);
    assert!(text.contains("Pair") && text.contains("2 books"), "{text}");
    let href = links.iter().find(|l| l.1.starts_with("/opds/books?series=")).unwrap().1.clone();
    let (text, _) = parse(&fetch(&server, &href, auth()).await);
    assert!(text.find("Book 01").unwrap() < text.find("Book 00").unwrap(), "{text}");
    assert!(text.contains("Book 1 of Pair."), "{text}");
}

#[tokio::test]
async fn only_app_passwords_open_the_catalogue() {
    let server = Server::new().await;
    let anonymous = fetch(&server, "/opds", None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert!(anonymous.headers["www-authenticate"].to_str().unwrap().starts_with("Basic realm="));
    // Neither the account password nor a browser's sign-in will do.
    assert_eq!(fetch(&server, "/opds", basic("admin", PASSWORD)).await.status, StatusCode::UNAUTHORIZED);
    let bearer = Some(format!("Bearer {}", server.admin));
    assert_eq!(fetch(&server, "/opds", bearer).await.status, StatusCode::UNAUTHORIZED);

    let body = json!({ "name": "x", "current_password": "not the password" });
    server.post("/auth/app-passwords", body).await.fails(422, "wrong_password");
    server
        .post("/auth/app-passwords", json!({ "name": " ", "current_password": PASSWORD }))
        .await
        .fails(422, "invalid_name");

    let made = create(&server, &server.admin, "Kitchen reader").await;
    let password = made["password"].as_str().unwrap().to_owned();
    let stored: String =
        db::query_scalar("SELECT hash FROM app_passwords").fetch_one(&server.inner.db.read).await.unwrap();
    assert!(!stored.contains(&password) && !stored.contains(&password.replace('-', "")));
    assert_eq!(server.get("/auth/app-passwords").await.ok()[0]["last_used_at"], Value::Null);

    // Typed without the dashes and with capitals, as a device keyboard might.
    let typed = password.replace('-', "").to_uppercase();
    assert_eq!(fetch(&server, "/opds", basic("admin", &typed)).await.status, StatusCode::OK);
    let listed = server.get("/auth/app-passwords").await.ok();
    assert_eq!(listed[0]["name"], "Kitchen reader");
    assert!(listed[0]["last_used_at"].is_i64());
    assert!(listed[0].get("password").is_none() && listed[0].get("hash").is_none());
    // It opens nothing but the catalogue.
    let request = Request::get("/api/v1/auth/me")
        .header("authorization", basic("admin", &password).unwrap())
        .body(Body::empty())
        .unwrap();
    assert_eq!(server.raw(request).await.status, StatusCode::UNAUTHORIZED);

    // Someone else can neither see it, revoke it, nor use it under their own name.
    let other = server.user("other", &[], true).await;
    let id = made["id"].as_str().unwrap();
    let theirs = server.send(Method::GET, "/auth/app-passwords", &other, None).await.ok();
    assert_eq!(theirs, json!([]));
    server
        .send(Method::DELETE, &format!("/auth/app-passwords/{id}"), &other, None)
        .await
        .fails(404, "app_password_not_found");
    assert_eq!(fetch(&server, "/opds", basic("other", &password)).await.status, StatusCode::UNAUTHORIZED);

    assert_eq!(server.delete(&format!("/auth/app-passwords/{id}")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(fetch(&server, "/opds", basic("admin", &password)).await.status, StatusCode::UNAUTHORIZED);

    let actions: Vec<String> =
        db::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'app_password.%' ORDER BY id")
            .fetch_all(&server.inner.db.read)
            .await
            .unwrap();
    assert!(actions.iter().any(|a| a == "app_password.created"));
    assert!(actions.iter().any(|a| a == "app_password.revoked"));
}

#[tokio::test]
async fn guessing_is_limited_and_does_not_lock_the_web_app() {
    let server = Server::new().await;
    let made = create(&server, &server.admin, "Reader").await;
    let password = made["password"].as_str().unwrap();
    for _ in 0..10 {
        let reply = fetch(&server, "/opds", basic("admin", "wrong")).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    let reply = fetch(&server, "/opds", basic("admin", "wrong")).await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
    // Someone else's guesses don't stop an app that has the right password.
    let reply = fetch(&server, "/opds", basic("admin", password)).await;
    assert_eq!(reply.status, StatusCode::OK);
    server.login("admin", PASSWORD).await.ok();
}

#[tokio::test]
async fn every_route_enforces_libraries_and_the_right_to_download() {
    let server = Server::new().await;
    epub(&server.media("open/a.epub"), "Open Book", "Ann");
    epub(&server.media("secret/b.epub"), "Secret Book", "Bob");
    let open = server.library("Open", "open").await;
    let secret = server.library("Secret", "secret").await;
    let hidden = server.works("q=secret").await[0]["id"].as_str().unwrap().to_owned();
    let book = server.get(&format!("/works/{hidden}")).await.ok();
    let file = book["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();
    let author = book["authors"][0]["id"].as_str().unwrap().to_owned();

    let token = server.user("reader", &[&open], true).await;
    let made = create(&server, &token, "Reader").await;
    let password = made["password"].as_str().unwrap().to_owned();
    let get = async |path: String| fetch(&server, &path, basic("reader", &password)).await;

    for path in [
        "/opds/books",
        "/opds/recent",
        "/opds/authors",
        "/opds/series",
        "/opds/libraries",
        "/opds/books?q=book",
    ] {
        let (text, _) = parse(&get(path.into()).await);
        assert!(!text.contains("Secret") && !text.contains("Bob") && !text.contains(&secret), "{text}");
        let json = document(&get(path.replacen("/opds", "/opds/v2", 1)).await, FEED).to_string();
        assert!(!json.contains("Secret") && !json.contains("Bob") && !json.contains(&secret), "{json}");
    }
    for path in [
        format!("/opds/libraries/{secret}"),
        format!("/opds/recent?library={secret}"),
        format!("/opds/books?library={secret}"),
        format!("/opds/books?author={author}"),
        format!("/opds/covers/{hidden}"),
        format!("/opds/files/{file}"),
        format!("/opds/v2/libraries/{secret}"),
        format!("/opds/v2/books?library={secret}"),
        format!("/opds/v2/publications/{hidden}"),
        format!("/opds/v2/covers/{hidden}"),
        format!("/opds/v2/files/{file}"),
    ] {
        assert_eq!(get(path.clone()).await.status, StatusCode::NOT_FOUND, "{path}");
    }

    let routes = [
        "/opds".to_owned(),
        "/opds/".to_owned(),
        "/opds/libraries".to_owned(),
        format!("/opds/libraries/{open}"),
        "/opds/books".to_owned(),
        "/opds/recent".to_owned(),
        "/opds/authors".to_owned(),
        "/opds/series".to_owned(),
        "/opds/search.xml".to_owned(),
        format!("/opds/covers/{hidden}"),
        format!("/opds/files/{file}"),
        "/opds/anything".to_owned(),
        "/opds/v2".to_owned(),
        "/opds/v2/".to_owned(),
        "/opds/v2/libraries".to_owned(),
        format!("/opds/v2/libraries/{open}"),
        "/opds/v2/books".to_owned(),
        "/opds/v2/recent".to_owned(),
        "/opds/v2/authors".to_owned(),
        "/opds/v2/series".to_owned(),
        format!("/opds/v2/publications/{hidden}"),
        format!("/opds/v2/covers/{hidden}"),
        format!("/opds/v2/files/{file}"),
    ];
    for path in &routes {
        assert_eq!(fetch(&server, path, None).await.status, StatusCode::UNAUTHORIZED, "{path}");
    }

    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let user = format!("/users/{id}");
    server.patch(&user, json!({ "can_download": false })).await.ok();
    for path in &routes {
        assert_eq!(get(path.clone()).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let body = json!({ "name": "y", "current_password": PASSWORD });
    server.send(Method::POST, "/auth/app-passwords", &token, Some(body)).await.fails(403, "forbidden");

    server.patch(&user, json!({ "can_download": true, "is_active": false })).await.ok();
    assert_eq!(get("/opds".into()).await.status, StatusCode::UNAUTHORIZED);
    server.patch(&user, json!({ "is_active": true })).await.ok();
    assert_eq!(get("/opds".into()).await.status, StatusCode::OK);
    // A new password ends every other way in.
    server.patch(&user, json!({ "password": "a different long one" })).await.ok();
    assert_eq!(get("/opds".into()).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn changing_your_own_password_revokes_app_passwords() {
    let server = Server::new().await;
    let made = create(&server, &server.admin, "Reader").await;
    let body = json!({ "current_password": PASSWORD, "new_password": "another long one" });
    assert_eq!(server.post("/auth/password", body).await.status, StatusCode::NO_CONTENT);
    let reply = fetch(&server, "/opds", basic("admin", made["password"].as_str().unwrap())).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(server.get("/auth/app-passwords").await.ok(), json!([]));
}

/// An OPDS 2.0 document of the given media type.
#[track_caller]
fn document(reply: &Reply, mime: &str) -> Value {
    let text = String::from_utf8_lossy(&reply.bytes);
    assert_eq!(reply.status, StatusCode::OK, "{text}");
    assert_eq!(reply.headers["content-type"], mime);
    assert_eq!(reply.headers["cache-control"], "private, no-store");
    serde_json::from_slice(&reply.bytes).unwrap()
}

/// The addresses of the links with this relation.
fn related<'a>(holder: &'a Value, rel: &str) -> Vec<&'a str> {
    let links = holder["links"].as_array().unwrap();
    links.iter().filter(|l| l["rel"] == rel).map(|l| l["href"].as_str().unwrap()).collect()
}

const FEED: &str = "application/opds+json";

#[tokio::test]
async fn the_json_catalogue_browses_searches_and_downloads() {
    let server = Server::new().await;
    epub(&server.media("books/a.epub"), "Ash &amp; Ember", "Ann Lee");
    std::fs::write(server.media("books/a.pdf"), b"%PDF-1.4 a").unwrap();
    server.library("Books", "books").await;
    let secret = create(&server, &server.admin, "Reader").await;
    let auth = || basic("admin", secret["password"].as_str().unwrap());
    let get = async |path: String| fetch(&server, &path, auth()).await;

    let root = document(&get("/opds/v2".into()).await, FEED);
    assert_eq!(related(&root, "self"), ["/opds/v2"]);
    assert_eq!(related(&root, "search"), ["/opds/v2/books{?query}"]);
    // Every place the catalogue points to is itself part of the JSON catalogue.
    for entry in root["navigation"].as_array().unwrap() {
        let href = entry["href"].as_str().unwrap();
        assert!(href.starts_with("/opds/v2/"), "{href}");
        document(&get(href.to_owned()).await, FEED);
    }
    assert_eq!(document(&get("/opds/v2/".into()).await, FEED), root);

    // What a person can type into a book has to stay within what the format allows.
    let work = server.works("q=ash").await[0]["id"].as_str().unwrap().to_owned();
    let change = json!({
        "subtitle": "A story", "description": "About <embers>.", "genres": ["Fantasy"],
        "series": [{ "name": "Fires", "sequence": "2.5" }]
    });
    server.patch(&format!("/works/{work}"), change).await.ok();

    let found = document(&get("/opds/v2/books?query=ash".into()).await, FEED);
    assert_eq!(found["metadata"]["numberOfItems"], 1);
    assert_eq!(related(&found, "self"), ["/opds/v2/books?query=ash"]);
    let book = &found["publications"][0];
    assert_eq!(book["metadata"]["title"], "Ash & Ember");
    assert_eq!(book["metadata"]["author"][0]["name"], "Ann Lee");
    assert_eq!(book["metadata"]["identifier"], "urn:isbn:9780306406157");
    assert_eq!(book["metadata"]["subject"], json!(["Fantasy"]));
    assert_eq!(book["metadata"]["belongsTo"]["series"], json!([{ "name": "Fires", "position": 2.5 }]));
    let downloads = related(book, ACQUIRE);
    assert_eq!(downloads.len(), 2, "one per format: {book}");
    for href in downloads {
        assert!(href.starts_with("/opds/v2/files/"), "{href}");
        assert_eq!(get(href.to_owned()).await.status, StatusCode::OK, "{href}");
    }
    for image in book["images"].as_array().unwrap() {
        let cover = get(image["href"].as_str().unwrap().to_owned()).await;
        assert_eq!(cover.headers["content-type"], "image/jpeg");
    }
    let own = related(book, "self")[0].to_owned();
    assert_eq!(&document(&get(own).await, "application/opds-publication+json"), book);

    // A search with no matches is still a feed with a way out of it.
    let none = document(&get("/opds/v2/books?query=nothing-like-it".into()).await, FEED);
    assert_eq!(none["metadata"]["numberOfItems"], 0);
    assert!(none.get("publications").is_none(), "{none}");
    assert_eq!(none["navigation"][0]["href"], "/opds/v2");

    assert_eq!(get("/opds/v2/nothing".into()).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_json_catalogue_has_pages_that_keep_the_search() {
    let server = Server::new().await;
    for n in 0..53 {
        epub(&server.media(&format!("books/{n:02}.epub")), &format!("Book {n:02}"), "Ann");
    }
    server.library("Books", "books").await;
    let secret = create(&server, &server.admin, "Reader").await;
    let auth = || basic("admin", secret["password"].as_str().unwrap());
    let get = async |path: String| document(&fetch(&server, &path, auth()).await, FEED);

    let first = get("/opds/v2/books?query=book".into()).await;
    assert_eq!(first["publications"].as_array().unwrap().len(), 50);
    assert_eq!(first["metadata"]["numberOfItems"], 53);
    assert_eq!(related(&first, "next"), ["/opds/v2/books?query=book&page=2"]);
    let second = get(related(&first, "next")[0].to_owned()).await;
    assert_eq!(second["publications"].as_array().unwrap().len(), 3);
    assert_eq!(second["metadata"]["currentPage"], 2);
    assert_eq!(related(&second, "previous"), ["/opds/v2/books?query=book"]);
    assert!(related(&second, "next").is_empty());
}
