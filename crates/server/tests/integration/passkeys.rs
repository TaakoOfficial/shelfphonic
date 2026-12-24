//! Passkeys, with a software authenticator that makes and signs what a real one would.

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde_json::{Value, json};

use crate::support::{PASSWORD, Reply, Server};
use crate::two_factor::enrol;

const PUBLIC: &str = "http://localhost:8484";

struct Authenticator {
    key: EcdsaKeyPair,
    id: [u8; 32],
    user: String,
    counter: u32,
}

/// A CBOR byte string.
fn bytes(data: &[u8]) -> Vec<u8> {
    let mut out = match data.len() {
        n @ 0..24 => vec![0x40 | n as u8],
        n @ 24..256 => vec![0x58, n as u8],
        n => vec![0x59, (n >> 8) as u8, n as u8],
    };
    out.extend_from_slice(data);
    out
}

fn client_data(kind: &str, options: &Value, origin: &str) -> Vec<u8> {
    json!({ "type": kind, "challenge": options["challenge"], "origin": origin, "crossOrigin": false })
        .to_string()
        .into_bytes()
}

impl Authenticator {
    fn new() -> Self {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        let mut id = [0; 32];
        random.fill(&mut id).unwrap();
        Self {
            key: EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap(),
            id,
            user: String::new(),
            counter: 0,
        }
    }

    /// The data both ceremonies sign over. `flags`: present, verified, with a new key.
    fn data(&self, flags: u8) -> Vec<u8> {
        let mut out = digest(&SHA256, b"localhost").as_ref().to_vec();
        out.push(flags);
        out.extend_from_slice(&self.counter.to_be_bytes());
        out
    }

    fn register(&mut self, options: &Value) -> Value {
        assert_eq!(options["authenticatorSelection"]["residentKey"], "required");
        assert_eq!(options["authenticatorSelection"]["userVerification"], "required");
        assert_eq!(options["rp"]["id"], "localhost");
        self.user = options["user"]["id"].as_str().unwrap().to_owned();
        let point = self.key.public_key().as_ref();
        // A COSE key: EC2, ES256, P-256, x, y.
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
        cose.extend(bytes(&point[1..33]));
        cose.push(0x22);
        cose.extend(bytes(&point[33..]));
        let mut data = self.data(0x45);
        data.extend_from_slice(&[0; 16]);
        data.extend_from_slice(&32u16.to_be_bytes());
        data.extend_from_slice(&self.id);
        data.extend(cose);
        let mut attestation = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData".to_vec();
        attestation.extend(bytes(&data));
        json!({
            "id": B64.encode(self.id), "rawId": B64.encode(self.id), "type": "public-key",
            "response": {
                "attestationObject": B64.encode(attestation),
                "clientDataJSON": B64.encode(client_data("webauthn.create", options, PUBLIC)),
            },
            "extensions": {},
        })
    }

    fn sign(&mut self, options: &Value, origin: &str, flags: u8) -> Value {
        self.counter += 1;
        let data = self.data(flags);
        let client = client_data("webauthn.get", options, origin);
        let mut signed = data.clone();
        signed.extend_from_slice(digest(&SHA256, &client).as_ref());
        let signature = self.key.sign(&SystemRandom::new(), &signed).unwrap();
        json!({
            "id": B64.encode(self.id), "rawId": B64.encode(self.id), "type": "public-key",
            "response": {
                "authenticatorData": B64.encode(data),
                "clientDataJSON": B64.encode(client),
                "signature": B64.encode(signature.as_ref()),
                "userHandle": self.user,
            },
            "extensions": {},
        })
    }
}

async fn server() -> Server {
    let mut server = Server::fresh(|config| config.public_url = Some(PUBLIC.into())).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    server
}

async fn post(server: &Server, path: &str, token: &str, body: Value) -> Reply {
    server.send(Method::POST, path, token, Some(body)).await
}

async fn add(server: &Server, token: &str, authenticator: &mut Authenticator, name: &str) -> Reply {
    let started = post(server, "/auth/passkeys/start", token, json!({ "password": PASSWORD })).await.ok();
    let credential = authenticator.register(&started["options"]);
    let body = json!({ "ceremony": started["ceremony"], "name": name, "credential": credential });
    post(server, "/auth/passkeys", token, body).await
}

async fn challenge(server: &Server) -> (Value, Value) {
    let reply = server.send(Method::POST, "/auth/passkey-sign-in/start", "", None).await.ok();
    // Offered as a button, not only as autofill, and naming no account.
    assert_eq!(reply["options"]["allowCredentials"], json!([]));
    assert_eq!(reply["options"]["userVerification"], "required");
    (reply["ceremony"].clone(), reply["options"].clone())
}

async fn answer(server: &Server, ceremony: &Value, credential: Value) -> Reply {
    let body = json!({ "ceremony": ceremony, "credential": credential, "token_delivery": "body" });
    post(server, "/auth/passkey-sign-in/finish", "", body).await
}

async fn sign_in(server: &Server, authenticator: &mut Authenticator) -> Reply {
    let (ceremony, options) = challenge(server).await;
    let credential = authenticator.sign(&options, PUBLIC, 0x05);
    answer(server, &ceremony, credential).await
}

#[tokio::test]
async fn a_passkey_signs_in_and_can_be_named_and_removed() {
    let server = server().await;
    let mut authenticator = Authenticator::new();
    server
        .post("/auth/passkeys/start", json!({ "password": "wrong password" }))
        .await
        .fails(422, "wrong_password");
    let added = add(&server, &server.admin, &mut authenticator, " Laptop ").await.ok();
    assert_eq!(added["name"], "Laptop");

    let session = sign_in(&server, &mut authenticator).await.ok();
    assert_eq!(session["user"]["username"], "admin");
    let id = added["id"].as_str().unwrap();
    let path = format!("/auth/passkeys/{id}");
    assert_eq!(server.patch(&path, json!({ "name": "Desk" })).await.status, StatusCode::NO_CONTENT);
    let own = server.get("/auth/sign-in").await.ok();
    assert_eq!(own["passkeys"][0]["name"], "Desk");
    assert!(own["passkeys"][0]["last_used_at"].is_i64());
    assert_eq!(own["passkey_origin"], PUBLIC);

    // Nobody else can rename or remove it.
    let reader = server.user("reader", &[], true).await;
    server.send(Method::DELETE, &path, &reader, None).await.fails(404, "passkey_not_found");
    assert_eq!(server.delete(&path).await.status, StatusCode::NO_CONTENT);
    // What the passkey had signed in is signed out with it; other sessions are not.
    let token = session["access_token"].as_str().unwrap();
    server.send(Method::GET, "/auth/me", token, None).await.fails(401, "unauthorized");
    server.get("/auth/me").await.ok();
    sign_in(&server, &mut authenticator).await.fails(401, "passkey_refused");
}

#[tokio::test]
async fn answers_that_do_not_check_out_are_refused() {
    let server = server().await;
    let mut authenticator = Authenticator::new();
    add(&server, &server.admin, &mut authenticator, "Key").await.ok();

    let (ceremony, options) = challenge(&server).await;
    let elsewhere = authenticator.sign(&options, "https://evil.example", 0x05);
    answer(&server, &ceremony, elsewhere).await.fails(401, "passkey_refused");
    // A challenge is good for one try.
    let right = authenticator.sign(&options, PUBLIC, 0x05);
    answer(&server, &ceremony, right).await.fails(409, "ceremony_expired");

    // The person must have been checked, not only present.
    let (ceremony, options) = challenge(&server).await;
    let unverified = authenticator.sign(&options, PUBLIC, 0x01);
    answer(&server, &ceremony, unverified).await.fails(401, "passkey_refused");

    // An answer to another challenge.
    let (_, old) = challenge(&server).await;
    let (ceremony, _) = challenge(&server).await;
    let stale = authenticator.sign(&old, PUBLIC, 0x05);
    answer(&server, &ceremony, stale).await.fails(401, "passkey_refused");

    // A counter that went backwards means a copy of the key.
    sign_in(&server, &mut authenticator).await.ok();
    authenticator.counter = 1;
    sign_in(&server, &mut authenticator).await.fails(401, "passkey_refused");

    // The same credential can't be added to a second account.
    let reader = server.user("reader", &[], true).await;
    add(&server, &reader, &mut authenticator, "Copy").await.fails(409, "passkey_taken");
}

#[tokio::test]
async fn no_code_is_asked_but_adding_one_takes_it_and_off_accounts_stay_out() {
    let server = server().await;
    let reader = server.user("reader", &[], true).await;
    let mut authenticator = Authenticator::new();
    add(&server, &reader, &mut authenticator, "Before").await.ok();
    let account = enrol(&server, &reader).await;
    // Made with the password alone, so it doesn't outlive turning the second step on.
    sign_in(&server, &mut authenticator).await.fails(401, "passkey_refused");
    post(&server, "/auth/passkeys/start", &reader, json!({ "password": PASSWORD }))
        .await
        .fails(422, "code_needed");
    let proof = json!({ "password": PASSWORD, "code": account.recovery[0] });
    let started = post(&server, "/auth/passkeys/start", &reader, proof).await.ok();
    let mut authenticator = Authenticator::new();
    let credential = authenticator.register(&started["options"]);
    let body = json!({ "ceremony": started["ceremony"], "name": "Phone", "credential": credential });
    post(&server, "/auth/passkeys", &reader, body).await.ok();
    let session = sign_in(&server, &mut authenticator).await.ok();
    let token = session["access_token"].as_str().unwrap().to_owned();

    let id = session["user"]["id"].as_str().unwrap().to_owned();
    server.patch(&format!("/users/{id}"), json!({ "is_active": false })).await.ok();
    sign_in(&server, &mut authenticator).await.fails(401, "account_off");
    server.patch(&format!("/users/{id}"), json!({ "is_active": true })).await.ok();
    let token_after = sign_in(&server, &mut authenticator).await.ok()["access_token"].clone();
    assert_ne!(token_after, token.as_str());

    // An administrator's reset removes them and signs the account out.
    let path = format!("/users/{id}/passkeys");
    assert_eq!(server.delete(&path).await.status, StatusCode::NO_CONTENT);
    server.delete(&path).await.fails(404, "passkey_not_found");
    server
        .send(Method::GET, "/auth/me", token_after.as_str().unwrap(), None)
        .await
        .fails(401, "unauthorized");
    sign_in(&server, &mut authenticator).await.fails(401, "passkey_refused");
}

#[tokio::test]
async fn wrong_answers_run_into_the_limit() {
    let server = server().await;
    let mut stranger = Authenticator::new();
    stranger.user = B64.encode([7; 16]);
    let (first, options) = challenge(&server).await;
    for _ in 0..30 {
        let (ceremony, options) = challenge(&server).await;
        let credential = stranger.sign(&options, PUBLIC, 0x05);
        answer(&server, &ceremony, credential).await.fails(401, "passkey_refused");
    }
    server.send(Method::POST, "/auth/passkey-sign-in/start", "", None).await.fails(429, "too_many_attempts");
    let credential = stranger.sign(&options, PUBLIC, 0x05);
    answer(&server, &first, credential).await.fails(429, "too_many_attempts");
}

#[tokio::test]
async fn passkeys_need_a_proper_public_address() {
    for address in
        [None, Some("http://192.168.1.5:8484"), Some("https://192.168.1.5"), Some("http://books.lan")]
    {
        let mut server = Server::fresh(|config| config.public_url = address.map(str::to_owned)).await;
        let body = json!({ "username": "admin", "password": PASSWORD });
        let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
        server.admin = session["access_token"].as_str().unwrap().to_owned();
        let methods = server.send(Method::GET, "/auth/methods", "", None).await.ok();
        assert!(methods["passkey_origin"].is_null(), "{address:?}");
        server
            .send(Method::POST, "/auth/passkey-sign-in/start", "", None)
            .await
            .fails(409, "passkeys_unavailable");
        server
            .post("/auth/passkeys/start", json!({ "password": PASSWORD }))
            .await
            .fails(409, "passkeys_unavailable");
    }
}

#[tokio::test]
async fn a_passkey_is_second_step_enough_for_an_administrator() {
    let server = Server::fresh(|config| {
        config.public_url = Some(PUBLIC.into());
        config.require_admin_two_factor = true;
    })
    .await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let token = post(&server, "/setup", "", body).await.ok()["access_token"].as_str().unwrap().to_owned();
    let mut authenticator = Authenticator::new();
    add(&server, &token, &mut authenticator, "Key").await.ok();
    // The session that added it was opened with a password alone.
    server.send(Method::GET, "/users", &token, None).await.fails(403, "two_factor_needed");

    let session = sign_in(&server, &mut authenticator).await.ok();
    assert_eq!(session["user"]["role"], "admin");
    let token = session["access_token"].as_str().unwrap();
    server.send(Method::GET, "/users", token, None).await.ok();
}
