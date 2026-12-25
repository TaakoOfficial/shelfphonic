//! Signing in with a provider, against one that runs inside the test and signs real tokens.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::Router;
use axum::body::Body;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use url::Url;

use crate::support::{PASSWORD, Reply, Server, config};
use crate::two_factor::{code, enrol, settle, wrong};

const PUBLIC: &str = "http://localhost:8484";
const CLIENT_ID: &str = "shelfphonic";
const CLIENT_SECRET: &str = "a secret from the provider";

struct Key {
    signing: EncodingKey,
    jwk: Value,
}

fn key() -> Key {
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
    let point = pair.public_key().as_ref();
    let jwk = json!({ "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": "one",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..]) });
    Key { signing: EncodingKey::from_ec_der(pkcs8.as_ref()), jwk }
}

/// One authorization the provider has agreed to.
struct Grant {
    challenge: String,
    redirect: String,
    claims: Value,
    /// Signed with a key the provider does not publish.
    forged: bool,
}

struct Fake {
    issuer: String,
    key: Key,
    other: Key,
    grants: Mutex<HashMap<String, Grant>>,
}

#[derive(serde::Deserialize)]
struct TokenRequest {
    grant_type: String,
    code: String,
    code_verifier: String,
    redirect_uri: String,
}

async fn discovery(State(fake): State<Arc<Fake>>) -> Response {
    let issuer = &fake.issuer;
    axum::Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["ES256"],
    }))
    .into_response()
}

async fn keys(State(fake): State<Arc<Fake>>) -> Response {
    axum::Json(json!({ "keys": [fake.key.jwk] })).into_response()
}

async fn token(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Form(request): Form<TokenRequest>,
) -> Response {
    let refused = |why: &str| {
        (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "invalid_grant", "error_description": why })))
            .into_response()
    };
    let basic = STANDARD.encode(format!("{CLIENT_ID}:{}", CLIENT_SECRET.replace(' ', "+")));
    if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some(&format!("Basic {basic}")) {
        return refused("wrong client secret");
    }
    let Some(grant) = fake.grants.lock().unwrap().remove(&request.code) else {
        return refused("unknown code");
    };
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, request.code_verifier.as_bytes());
    if request.grant_type != "authorization_code"
        || request.redirect_uri != grant.redirect
        || URL_SAFE_NO_PAD.encode(digest.as_ref()) != grant.challenge
    {
        return refused("the request doesn't match the authorization");
    }
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("one".into());
    let signing = if grant.forged { &fake.other.signing } else { &fake.key.signing };
    let id_token = jsonwebtoken::encode(&header, &grant.claims, signing).unwrap();
    axum::Json(json!({ "access_token": "opaque", "token_type": "Bearer", "id_token": id_token }))
        .into_response()
}

async fn provider() -> Arc<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = Arc::new(Fake {
        issuer: format!("http://{}", listener.local_addr().unwrap()),
        key: key(),
        other: key(),
        grants: Mutex::default(),
    });
    let router = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/keys", get(keys))
        .route("/token", post(token))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    fake
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// What the person at the provider agrees to, and how the answer may be spoiled.
#[derive(Default)]
struct Person {
    subject: &'static str,
    username: &'static str,
    email: &'static str,
    change: Option<(&'static str, Value)>,
    forged: bool,
}

fn person(subject: &'static str) -> Person {
    Person { subject, username: "admin", email: "admin@example.com", ..Person::default() }
}

impl Fake {
    /// Stands in for the provider's sign-in page: returns the query it sends people back with.
    fn agree(&self, location: &str, person: Person) -> String {
        let url = Url::parse(location).unwrap();
        assert!(location.starts_with(&format!("{}/authorize?", self.issuer)), "{location}");
        let asked: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["client_id"], CLIENT_ID);
        assert_eq!(asked["code_challenge_method"], "S256");
        assert_eq!(asked["redirect_uri"], format!("{PUBLIC}/api/v1/auth/oidc/callback"));
        assert!(asked["scope"].split(' ').any(|s| s == "openid"));
        let mut claims = json!({
            "iss": self.issuer, "aud": CLIENT_ID, "sub": person.subject, "nonce": asked["nonce"],
            "iat": now(), "exp": now() + 300, "preferred_username": person.username,
            "email": person.email, "email_verified": true,
        });
        if let Some((name, value)) = person.change {
            claims[name] = value;
        }
        let code = format!("code-for-{}", asked["state"]);
        let grant = Grant {
            challenge: asked["code_challenge"].clone(),
            redirect: asked["redirect_uri"].clone(),
            claims,
            forged: person.forged,
        };
        self.grants.lock().unwrap().insert(code.clone(), grant);
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", &code)
            .append_pair("state", &asked["state"])
            .finish()
    }
}

async fn server(fake: &Fake, create_accounts: bool) -> Server {
    let mut server = Server::fresh(|config| {
        config.public_url = Some(PUBLIC.into());
        config.oidc_allow = vec!["127.0.0.1".into()];
    })
    .await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    assert_eq!(save(&server, fake, create_accounts).await.status, StatusCode::NO_CONTENT);
    server
}

async fn save(server: &Server, fake: &Fake, create_accounts: bool) -> Reply {
    let body = json!({ "enabled": true, "issuer": fake.issuer, "client_id": CLIENT_ID,
        "client_secret": CLIENT_SECRET, "label": "Home", "create_accounts": create_accounts,
        "new_accounts_all_libraries": false });
    server.put("/oidc/provider", body).await
}

fn header_of(reply: &Reply, name: header::HeaderName) -> String {
    reply.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default()
}

/// The named cookie of a reply, as `name=value`, and its attributes.
fn cookie(reply: &Reply, name: &str) -> Option<(String, String)> {
    reply.headers.get_all(header::SET_COOKIE).iter().find_map(|v| {
        let (pair, rest) = v.to_str().unwrap().split_once("; ")?;
        (pair.split_once('=')?.0 == name).then(|| (pair.to_owned(), rest.to_owned()))
    })
}

async fn visit(server: &Server, uri: &str, cookies: &str) -> Reply {
    let mut request = Request::builder().uri(uri);
    if !cookies.is_empty() {
        request = request.header(header::COOKIE, cookies);
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

/// Leaves for the provider: where it was sent, and the cookie that must come back.
async fn start(server: &Server) -> (String, String) {
    let reply = visit(server, "/api/v1/auth/oidc/start?next=%2Flibrary", "").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let (pair, attributes) = cookie(&reply, "shelfphonic_oidc").unwrap();
    assert!(attributes.contains("HttpOnly") && attributes.contains("SameSite=Lax"), "{attributes}");
    (header_of(&reply, header::LOCATION), pair)
}

async fn come_back(server: &Server, query: &str, ticket: &str) -> Reply {
    let reply = visit(server, &format!("/api/v1/auth/oidc/callback?{query}"), ticket).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", String::from_utf8_lossy(&reply.bytes));
    reply
}

/// A whole sign-in by someone at the provider.
async fn sign_in(server: &Server, fake: &Fake, who: Person) -> Reply {
    let (location, ticket) = start(server).await;
    let query = fake.agree(&location, who);
    come_back(server, &query, &ticket).await
}

async fn link(server: &Server, fake: &Fake, token: &str, who: Person) -> Reply {
    let body = json!({ "password": PASSWORD });
    let reply = server.send(Method::POST, "/auth/oidc/link", token, Some(body)).await;
    let (ticket, _) = cookie(&reply, "shelfphonic_oidc").unwrap();
    let url = reply.ok()["url"].as_str().unwrap().to_owned();
    let query = fake.agree(&url, who);
    come_back(server, &query, &ticket).await
}

/// Who the cookies of a finished sign-in belong to.
async fn signed_in_as(server: &Server, reply: &Reply) -> Value {
    let (refresh, attributes) = cookie(reply, "shelfphonic_refresh").expect("no session was started");
    assert!(attributes.contains("SameSite=Strict"), "{attributes}");
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/refresh")
        .header(header::COOKIE, refresh)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    server.raw(request).await.ok()["user"].clone()
}

#[track_caller]
fn refused(reply: &Reply, to: &str) {
    assert_eq!(header_of(reply, header::LOCATION), to);
    assert!(cookie(reply, "shelfphonic_refresh").is_none(), "a session was started");
}

async fn accounts(server: &Server) -> Vec<Value> {
    server.get("/users").await.ok().as_array().unwrap().clone()
}

#[tokio::test]
async fn an_account_is_reached_only_once_its_owner_has_linked_it() {
    let fake = provider().await;
    let server = server(&fake, false).await;
    let methods = server.send(Method::GET, "/auth/methods", "", None).await.ok();
    assert_eq!(methods["provider"]["label"], "Home");
    assert_eq!(methods["provider"]["start_url"], format!("{PUBLIC}/api/v1/auth/oidc/start"));

    // The same username and a verified address are not enough.
    refused(&sign_in(&server, &fake, person("s-1")).await, "/login?sso=not_linked");
    assert_eq!(accounts(&server).await.len(), 1);
    assert_eq!(accounts(&server).await[0]["provider_linked"], false);

    // Linking takes the password, not only a session.
    let wrong_password = json!({ "password": "not it at all" });
    server.post("/auth/oidc/link", wrong_password).await.fails(422, "wrong_password");
    refused(&link(&server, &fake, &server.admin, person("s-1")).await, "/settings?sso=linked");
    let own = server.get("/auth/sign-in").await.ok();
    assert_eq!(own["linked_as"], "admin@example.com");

    let reply = sign_in(&server, &fake, person("s-1")).await;
    assert_eq!(header_of(&reply, header::LOCATION), "/library");
    let me = signed_in_as(&server, &reply).await;
    assert_eq!((me["username"].as_str(), me["role"].as_str()), (Some("admin"), Some("admin")));
    // Someone else at the same provider, with the same name and address, is still nobody.
    refused(&sign_in(&server, &fake, person("s-2")).await, "/login?sso=not_linked");

    // One provider account opens one account here.
    let other = server.user("reader", &[], true).await;
    refused(&link(&server, &fake, &other, person("s-1")).await, "/settings?sso=taken");

    // Unlinking ends it.
    let body = json!({ "password": PASSWORD });
    assert_eq!(server.post("/auth/oidc/unlink", body).await.status, StatusCode::NO_CONTENT);
    refused(&sign_in(&server, &fake, person("s-1")).await, "/login?sso=not_linked");
}

#[tokio::test]
async fn answers_that_do_not_check_out_are_refused() {
    let fake = provider().await;
    let server = server(&fake, true).await;
    let spoiled = [
        Person { forged: true, ..person("s") },
        Person { change: Some(("aud", json!("another-app"))), ..person("s") },
        Person { change: Some(("aud", json!([CLIENT_ID, "another-app"]))), ..person("s") },
        Person { change: Some(("iss", json!("http://127.0.0.1:1"))), ..person("s") },
        Person { change: Some(("exp", json!(now() - 600))), ..person("s") },
        Person { change: Some(("nonce", json!("from another sign-in"))), ..person("s") },
        Person { change: Some(("sub", json!(""))), ..person("s") },
    ];
    for who in spoiled {
        refused(&sign_in(&server, &fake, who).await, "/login?sso=failed");
    }
    assert_eq!(accounts(&server).await.len(), 1, "no account came of them");

    let (location, ticket) = start(&server).await;
    let query = fake.agree(&location, person("s"));
    // Without the cookie, as in someone else's browser; and with another state.
    refused(&come_back(&server, &query, "").await, "/login?sso=expired");
    let other_state = format!("{}x", query);
    refused(&come_back(&server, &other_state, &ticket).await, "/login?sso=expired");
    // Each trip can be finished once, however it went.
    refused(&come_back(&server, &query, &ticket).await, "/login?sso=expired");

    let (_, ticket) = start(&server).await;
    refused(&come_back(&server, "error=access_denied", &ticket).await, "/login?sso=expired");
}

#[tokio::test]
async fn new_accounts_are_made_only_when_allowed_and_never_take_over() {
    let fake = provider().await;
    let server = server(&fake, true).await;
    let reply = sign_in(&server, &fake, person("s-new")).await;
    let me = signed_in_as(&server, &reply).await;
    // "admin" was taken, so a new account got another name and nothing of the old one.
    assert_eq!((me["username"].as_str(), me["role"].as_str()), (Some("admin 2"), Some("user")));
    assert_eq!(me["can_edit"], false);
    let made = accounts(&server).await.into_iter().find(|u| u["username"] == "admin 2").unwrap();
    assert_eq!(made["all_libraries"], false);
    assert_eq!(made["provider_linked"], true);
    // The second visit finds it again.
    let again = sign_in(&server, &fake, person("s-new")).await;
    assert_eq!(signed_in_as(&server, &again).await["id"], me["id"]);
    assert_eq!(accounts(&server).await.len(), 2);
    server.login("admin 2", "").await.fails(401, "bad_credentials");

    // Without a password, the provider is the only way in and can't be unlinked.
    let token = {
        let (refresh, _) = cookie(&again, "shelfphonic_refresh").unwrap();
        let body = json!({ "refresh_token": refresh.split_once('=').unwrap().1 });
        let session = server.send(Method::POST, "/auth/refresh", "", Some(body)).await.ok();
        session["access_token"].as_str().unwrap().to_owned()
    };
    server
        .send(Method::POST, "/auth/oidc/unlink", &token, Some(json!({ "password": "" })))
        .await
        .fails(409, "last_sign_in_method");

    // Turned off is off, however they sign in; and their session ends.
    let id = me["id"].as_str().unwrap();
    server.patch(&format!("/users/{id}"), json!({ "is_active": false })).await.ok();
    refused(&sign_in(&server, &fake, person("s-new")).await, "/login?sso=disabled");
    server.send(Method::GET, "/auth/me", &token, None).await.fails(401, "unauthorized");
}

#[tokio::test]
async fn two_step_sign_in_is_still_asked_for_after_the_provider() {
    let fake = provider().await;
    let server = server(&fake, false).await;
    link(&server, &fake, &server.admin, person("s-1")).await;
    let account = enrol(&server, &server.admin).await;

    let reply = sign_in(&server, &fake, person("s-1")).await;
    assert_eq!(header_of(&reply, header::LOCATION), "/login?sso=code&next=%2Flibrary");
    assert!(cookie(&reply, "shelfphonic_refresh").is_none());
    let (mut ticket, _) = cookie(&reply, "shelfphonic_oidc").unwrap();

    let send = async |ticket: &str, typed: String| {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/oidc/code")
            .header(header::COOKIE, ticket)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "code": typed, "token_delivery": "body" }).to_string()))
            .unwrap();
        server.raw(request).await
    };
    send("", "123456".into()).await.fails(409, "ceremony_expired");
    let answer = send(&ticket, wrong(&account.secret)).await;
    let (next, _) = cookie(&answer, "shelfphonic_oidc").unwrap();
    answer.fails(401, "wrong_code");
    send(&ticket, code(&account.secret, 0)).await.fails(409, "ceremony_expired");
    ticket = next;
    settle().await;
    let session = send(&ticket, code(&account.secret, 0)).await.ok();
    assert_eq!(session["user"]["username"], "admin");
}

#[tokio::test]
async fn the_provider_settings_are_an_administrators_and_keep_their_secret() {
    let fake = provider().await;
    let server = server(&fake, false).await;
    let page = server.get("/oidc/provider").await.ok();
    assert_eq!(page["redirect_uri"], format!("{PUBLIC}/api/v1/auth/oidc/callback"));
    assert_eq!(page["provider"]["has_client_secret"], true);
    assert!(!page.to_string().contains(CLIENT_SECRET));
    let database = std::fs::read(config(server.data()).database_path()).unwrap();
    let log = std::fs::read(server.data().join("shelfphonic.db-wal")).unwrap_or_default();
    for bytes in [database, log] {
        assert!(!bytes.windows(CLIENT_SECRET.len()).any(|w| w == CLIENT_SECRET.as_bytes()));
    }

    let reader = server.user("reader", &[], true).await;
    server.send(Method::GET, "/oidc/provider", &reader, None).await.fails(403, "forbidden");

    // Another issuer may not be sent the saved secret.
    let mut body = json!({ "enabled": false, "issuer": "https://id.example.com", "client_id": CLIENT_ID,
        "label": "Home", "create_accounts": false, "new_accounts_all_libraries": false });
    server.put("/oidc/provider", body.clone()).await.fails(422, "secret_needed");
    // A private address that nobody listed is not contacted, nor is plain http on the internet.
    for issuer in ["https://10.0.0.1", "http://93.184.216.34"] {
        body["enabled"] = json!(true);
        body["issuer"] = json!(issuer);
        body["client_secret"] = json!("x");
        server.put("/oidc/provider", body.clone()).await.fails(422, "provider_unreachable");
    }

    // An administrator can unlink someone else, which signs them out.
    link(&server, &fake, &reader, person("s-9")).await;
    let users = accounts(&server).await;
    let id = users.iter().find(|u| u["username"] == "reader").unwrap()["id"].as_str().unwrap();
    server.send(Method::DELETE, &format!("/users/{id}/oidc"), &reader, None).await.fails(403, "forbidden");
    assert_eq!(server.delete(&format!("/users/{id}/oidc")).await.status, StatusCode::NO_CONTENT);
    server.send(Method::GET, "/auth/me", &reader, None).await.fails(401, "unauthorized");
    refused(&sign_in(&server, &fake, person("s-9")).await, "/login?sso=not_linked");

    assert_eq!(server.delete("/oidc/provider").await.status, StatusCode::NO_CONTENT);
    let gone = visit(&server, "/api/v1/auth/oidc/start", "").await;
    assert_eq!(header_of(&gone, header::LOCATION), "/login?sso=off");
}

#[tokio::test]
async fn the_provider_makes_no_account_past_the_limit() {
    let token = "0123456789abcdef0123456789abcdef";
    let fake = provider().await;
    let mut server = Server::fresh(|config| {
        config.public_url = Some(PUBLIC.into());
        config.oidc_allow = vec!["127.0.0.1".into()];
        config.management_token = Some(token.into());
    })
    .await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    assert_eq!(save(&server, &fake, true).await.status, StatusCode::NO_CONTENT);
    let limits = json!({ "max_users": 1 });
    server.app(Method::PUT, "/management/v1/limits", token, Some(limits)).await.ok();

    let reply = sign_in(&server, &fake, person("s-9")).await;
    assert!(cookie(&reply, "shelfphonic_refresh").is_none(), "a session was started");
    assert_eq!(accounts(&server).await.len(), 1);
}
