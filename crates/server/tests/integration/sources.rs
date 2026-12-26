//! The library catalogues as sources of details and of ages, against a stand-in on this
//! computer that answers as their SRU services do.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::plugin_features::{Scripted, ok};
use crate::plugins::{id_of, install, wait_for};
use crate::support::{PASSWORD, Server, epub};

#[derive(Clone, Default)]
struct StandIn {
    asked: Arc<Mutex<Vec<String>>>,
    /// Answer the Library of Congress's searches with a web page, as it does to callers who
    /// ask too much.
    limited: Arc<AtomicBool>,
}

impl StandIn {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn record(id: &str, year: u16, fields: &str) -> String {
    format!(
        r#"<record><recordSchema>marcxml</recordSchema><recordData><record xmlns="http://www.loc.gov/MARC21/slim">
        <leader>00000nam a2200000 a 4500</leader><controlfield tag="001">{id}</controlfield>
        <controlfield tag="008">000000s{year}    xx            000 1 eng  </controlfield>
        <datafield tag="100" ind1="1" ind2=" "><subfield code="a">Shelley, Mary,</subfield></datafield>
        <datafield tag="245" ind1="1" ind2="0"><subfield code="a">Frankenstein /</subfield></datafield>
        {fields}</record></recordData></record>"#
    )
}

fn field(tag: &str, ind1: &str, code: &str, value: &str) -> String {
    format!(
        r#"<datafield tag="{tag}" ind1="{ind1}" ind2=" "><subfield code="{code}">{value}</subfield></datafield>"#
    )
}

fn answer_with(records: &[String]) -> Response {
    let body = format!(
        r#"<?xml version="1.0"?><searchRetrieveResponse xmlns="http://www.loc.gov/zing/srw/">
        <version>1.1</version><numberOfRecords>{}</numberOfRecords><records>{}</records></searchRetrieveResponse>"#,
        records.len(),
        records.concat()
    );
    body.into_response()
}

async fn answer(State(stand_in): State<StandIn>, request: HttpRequest) -> Response {
    stand_in.asked.lock().unwrap().push(request.uri().to_string());
    match request.uri().path() {
        "/dnb" => answer_with(&[
            record("11", 2019, &field("653", " ", "a", "(Zielgruppe)ab 12 bis 99 Jahre")),
            record("12", 2001, &field("653", " ", "a", "(Zielgruppe)ab 14 Jahre")),
        ]),
        "/loc" if stand_in.limited.load(Ordering::Relaxed) => {
            "<!DOCTYPE html><title>Wait</title>".into_response()
        }
        "/loc" => answer_with(&[record(
            "21",
            1998,
            &(field("521", "1", "a", "Ages 9-12.") + &field("520", " ", "a", "A creature and its maker.")),
        )]),
        _ => axum::Json(json!({ "docs": [] })).into_response(),
    }
}

async fn server() -> (Server, StandIn, String, String) {
    let stand_in = StandIn::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().fallback(answer).with_state(stand_in.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let server = Server::new()
        .await
        .restart(|c| {
            c.outbound_allow = vec!["127.0.0.1".into()];
            c.plugin_allow = vec!["127.0.0.1/32".into()];
            c.openlibrary_url = address.clone();
            c.openlibrary_covers_url = address.clone();
            c.dnb_url = format!("{address}/dnb");
            c.loc_url = format!("{address}/loc");
        })
        .await;
    epub(&server.media("books/Mary Shelley/Frankenstein.epub"), "Frankenstein", "Mary Shelley");
    let library = server.library("Books", "books").await;
    let id = server.only_work().await["id"].as_str().unwrap().to_owned();
    (server, stand_in, library, id)
}

async fn turn_on(server: &Server, source: &str) {
    server.put("/metadata", json!({ "source": source, "enabled": true })).await.ok();
}

async fn account(server: &Server, name: &str, library: &str, extra: Value) -> String {
    let mut body = json!({ "username": name, "password": PASSWORD, "role": "user", "can_download": false,
                           "can_edit": false, "all_libraries": false, "library_ids": [library] });
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    server.post("/users", body).await.ok();
    server.login(name, PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned()
}

async fn suggestions(server: &Server) -> Vec<Value> {
    server.get("/rating-suggestions").await.ok()["items"].as_array().unwrap().clone()
}

fn search(id: &str, source: &str) -> String {
    format!("/works/{id}/matches?title=Frankenstein&author=Mary%20Shelley&source={source}")
}

#[tokio::test]
async fn each_source_is_off_until_turned_on_by_itself() {
    let (server, stand_in, library, id) = server().await;
    let settings = server.get("/metadata").await.ok();
    assert_eq!(settings["enabled"], false);
    let listed: Vec<(&str, bool)> = settings["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["enabled"].as_bool().unwrap()))
        .collect();
    assert_eq!(listed, [("openlibrary", false), ("dnb", false), ("loc", false)]);

    turn_on(&server, "openlibrary").await;
    server.get(&search(&id, "dnb")).await.fails(409, "lookup_off");
    server.get(&search(&id, "loc")).await.fails(409, "lookup_off");
    let start = json!({ "missing_in": library, "source": "loc" });
    server.post("/matching", start).await.fails(409, "lookup_off");
    assert!(stand_in.asked().is_empty(), "{:?}", stand_in.asked());
}

#[tokio::test]
async fn an_age_is_only_suggested_and_never_loosens_by_itself() {
    let (server, stand_in, library, id) = server().await;
    turn_on(&server, "dnb").await;
    turn_on(&server, "loc").await;
    let limit = json!({ "max_age_rating": 10, "allow_unrated": false });
    let child = account(&server, "child", &library, limit).await;
    let editor = account(&server, "editor", &library, json!({ "can_edit": true })).await;
    let path = format!("/works/{id}");

    let found = server.send(Method::GET, &search(&id, "dnb"), &editor, None).await.ok();
    let [book] = found.as_array().unwrap().as_slice() else { panic!("{found}") };
    assert_eq!(book["authors"], json!(["Mary Shelley"]));
    assert_eq!((&book["age_rating"], &book["published_year"]), (&json!(14), &json!(2001)));
    assert_eq!(book["age_statement"], "(Zielgruppe)ab 14 Jahre");
    let asked = stand_in.asked();
    assert!(
        asked[0].contains("query=tit%3D%22Frankenstein%22+and+per%3D%22Mary+Shelley%22+and+mat%3Dbooks"),
        "{asked:?}"
    );
    assert!(!asked[0].contains(&id) && !asked[0].contains("editor"), "{asked:?}");

    // Looking it up changes nothing by itself.
    assert_eq!(server.get(&path).await.ok()["age_rating"], Value::Null);
    let waiting = suggestions(&server).await;
    assert_eq!(
        (&waiting[0]["source"], &waiting[0]["age"], &waiting[0]["current"]),
        (&json!("dnb"), &json!(14), &Value::Null)
    );

    // Only an administrator decides.
    let accept = format!("/rating-suggestions/{id}/dnb/accept");
    server.send(Method::GET, "/rating-suggestions", &editor, None).await.fails(403, "forbidden");
    server.send(Method::POST, &accept, &editor, Some(json!({ "age": 14 }))).await.fails(403, "forbidden");
    let dismiss = format!("/rating-suggestions/{id}/dnb");
    server.send(Method::DELETE, &dismiss, &editor, None).await.fails(403, "forbidden");
    server.post(&accept, json!({ "age": 3 })).await.fails(404, "suggestion_not_found");

    // Once accepted it holds accounts to it, and scans leave it.
    assert_eq!(server.post(&accept, json!({ "age": 14 })).await.status.as_u16(), 204);
    let work = server.get(&path).await.ok();
    assert_eq!(work["age_rating"], 14);
    assert!(work["locked_fields"].as_array().unwrap().contains(&json!("age_rating")));
    server.send(Method::GET, &path, &child, None).await.fails(404, "work_not_found");
    assert!(suggestions(&server).await.is_empty(), "it says what the book says");

    // A lower age from elsewhere is flagged, and refused unless it is meant.
    server.get(&search(&id, "loc")).await.ok();
    let lower = suggestions(&server).await;
    assert_eq!(
        (&lower[0]["source"], &lower[0]["age"], &lower[0]["current"]),
        (&json!("loc"), &json!(9), &json!(14))
    );
    let accept = format!("/rating-suggestions/{id}/loc/accept");
    server.post(&accept, json!({ "age": 9 })).await.fails(409, "rating_would_loosen");
    assert_eq!(server.get(&path).await.ok()["age_rating"], 14);
    server.send(Method::GET, &path, &child, None).await.fails(404, "work_not_found");

    // Dismissed, it stays away although the source goes on saying it.
    assert_eq!(server.delete(&format!("/rating-suggestions/{id}/loc")).await.status.as_u16(), 204);
    server.get(&search(&id, "loc")).await.ok();
    assert!(suggestions(&server).await.is_empty());

    // Meant, it is applied.
    server.patch(&path, json!({ "age_rating": 16 })).await.ok();
    let waiting = suggestions(&server).await;
    assert_eq!(waiting[0]["source"], "dnb", "{waiting:?}");
    let accept = format!("/rating-suggestions/{id}/dnb/accept");
    let meant = json!({ "age": 14, "allow_lower": true });
    assert_eq!(server.post(&accept, meant).await.status.as_u16(), 204);
    assert_eq!(server.get(&path).await.ok()["age_rating"], 14);
}

#[tokio::test]
async fn a_run_over_many_books_takes_details_from_its_source_and_leaves_the_age() {
    let (server, stand_in, library, id) = server().await;
    turn_on(&server, "loc").await;
    stand_in.limited.store(true, Ordering::Relaxed);
    let start = json!({ "missing_in": library, "source": "loc", "apply_confident": true });
    let started = server.post("/matching", start).await.ok();
    assert_eq!(started["run"]["source"], "loc");

    let run = || async { server.get("/matching").await.ok()["run"].clone() };
    let mut waiting = run().await;
    for _ in 0..1200 {
        if waiting["note"].is_string() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        waiting = run().await;
    }
    assert!(waiting["note"].as_str().unwrap().contains("Library of Congress is limiting"), "{waiting}");
    assert_eq!(waiting["state"], "looking");
    server.delete("/matching").await.ok();

    // Its rest is its own: another source can still be asked.
    turn_on(&server, "dnb").await;
    let start = json!({ "work_ids": [id], "source": "dnb", "apply_confident": true });
    server.post("/matching", start).await.ok();
    let mut done = run().await;
    for _ in 0..1200 {
        if done["state"] != "looking" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        done = run().await;
    }
    assert_eq!(done["state"], "done", "{done}");
    // An edition's year is not the first one, so only a person takes it; nor is the age taken.
    let work = server.get(&format!("/works/{id}")).await.ok();
    assert_eq!((&work["published_year"], &work["age_rating"]), (&Value::Null, &Value::Null));
    assert_eq!(suggestions(&server).await[0]["age"], 14);
    let items = server.get("/matching/items?show=review").await.ok();
    assert_eq!(items["items"][0]["match_age_rating"], 14, "{items}");
}

#[tokio::test]
async fn a_catalogue_run_and_a_plugin_run_each_go_their_own_way() {
    let (server, stand_in, library, id) = server().await;
    turn_on(&server, "loc").await;
    stand_in.limited.store(true, Ordering::Relaxed);
    let (scripted, address) =
        Scripted::start(&["metadata"], &["metadata.search", "metadata.match_many"], |_, _| {
            ok(json!({ "matches": [{
                "id": "f", "title": "Frankenstein", "authors": ["Mary Shelley"],
                "published_year": 1818, "description": "From a plugin.", "age_rating": 3
            }] }))
        })
        .await;
    let plugin = id_of(&install(&server, &address).await.0);
    let editor = account(&server, "editor", &library, json!({ "can_edit": true })).await;
    let catalogue = async || server.send(Method::GET, "/matching", &editor, None).await.ok()["run"].clone();
    let own = async || server.get("/matching").await.ok()["run"].clone();

    let start = json!({ "work_ids": [id], "source": "loc" });
    server.send(Method::POST, "/matching", &editor, Some(start)).await.ok();
    wait_for("the catalogue's rest", async || catalogue().await["note"].is_string()).await;

    // The catalogue's rest holds nothing back from the plugin.
    server.post("/matching", json!({ "work_ids": [id], "source": plugin })).await.ok();
    wait_for("the plugin's run", async || own().await["state"] == "done").await;
    let done = own().await;
    assert_eq!((&done["plugin"], &done["source"]), (&json!(true), &json!(plugin)), "{done}");
    assert_eq!(done["source_name"], "Scripted");
    assert_eq!(done["counts"]["proposed"], 1, "{done}");
    let inputs: Vec<Value> = scripted
        .calls()
        .iter()
        .filter(|c| c["operation"] == "metadata.search")
        .map(|c| c["input"].clone())
        .collect();
    assert_eq!(inputs, [json!({ "title": "Frankenstein", "author": "Mary Shelley" })]);

    // What a plugin finds is never called certain, used by itself, or taken as an age.
    let item = server.get("/matching/items?show=review").await.ok()["items"][0].clone();
    assert_eq!((&item["confident"], &item["match_age_rating"]), (&json!(false), &Value::Null), "{item}");
    assert!(suggestions(&server).await.is_empty());
    assert_eq!(server.get(&format!("/works/{id}")).await.ok()["description"], Value::Null);

    // An unfinished run is in the way of another, wherever that one would look.
    turn_on(&server, "dnb").await;
    let another = json!({ "work_ids": [id], "source": "dnb" });
    server.post("/matching", another).await.fails(409, "run_unfinished");

    // Taking it needs no built-in source, and fills the year, which the plugin is trusted for
    // as Open Library is.
    server.put("/metadata", json!({ "source": "loc", "enabled": false })).await.ok();
    server.put("/metadata", json!({ "source": "dnb", "enabled": false })).await.ok();
    let taken = server.post("/matching/accept", json!({ "work_ids": [id] })).await.ok();
    assert_eq!(taken["accepted"], 1);
    let work = server.get(&format!("/works/{id}")).await.ok();
    assert_eq!((&work["description"], &work["published_year"]), (&json!("From a plugin."), &json!(1818)));

    // The other run is untouched, and waits for its source.
    let waiting = catalogue().await;
    assert_eq!((&waiting["plugin"], &waiting["source"]), (&json!(false), &json!("loc")), "{waiting}");
    assert_eq!(waiting["source_name"], "Library of Congress");
    assert_eq!((&waiting["state"], &waiting["counts"]["waiting"]), (&json!("looking"), &json!(1)));
}
