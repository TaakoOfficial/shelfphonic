//! Two-step sign-in: setting it up, signing in with it, and every way round it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::hmac;
use axum::http::Method;
use serde_json::{Value, json};

use crate::support::{PASSWORD, Reply, Server};

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// Waits out the end of a time step, so that the codes made next stay current for a while.
pub(crate) async fn settle() {
    if now() % 30 > 20 {
        tokio::time::sleep(Duration::from_secs(31 - now() % 30)).await;
    }
}

/// The time step it is now. A code belongs to one.
fn step() -> u64 {
    now() / 30
}

/// What an authenticator app would show, `offset` steps from now.
pub(crate) fn code(secret: &str, offset: i64) -> String {
    code_at(secret, step().checked_add_signed(offset).unwrap())
}

/// The code of one time step. A test that means a particular code, such as a spent one,
/// names its step: counted from now, it would be another code once a step had passed.
fn code_at(secret: &str, step: u64) -> String {
    let (mut key, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
    for letter in secret.bytes() {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|&c| c == letter).unwrap();
        buffer = (buffer << 5) | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            key.push((buffer >> bits) as u8);
        }
    }
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let digest = hmac::sign(&key, &step.to_be_bytes());
    let digest = digest.as_ref();
    let at = usize::from(digest[19] & 15);
    let number = u32::from_be_bytes(digest[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", number % 1_000_000)
}

/// Six digits that no step near now produces.
pub(crate) fn wrong(secret: &str) -> String {
    let near: Vec<_> = (-2..=2).map(|offset| code(secret, offset)).collect();
    (0..10).map(|n| format!("{n}{n}{n}{n}{n}{n}")).find(|c| !near.contains(c)).unwrap()
}

pub(crate) struct Account {
    pub(crate) secret: String,
    pub(crate) recovery: Vec<String>,
    token: String,
    /// The step of the code that turned it on, which is spent.
    spent: u64,
}

async fn post(server: &Server, path: &str, token: &str, body: Value) -> Reply {
    server.send(Method::POST, path, token, Some(body)).await
}

/// Turns two-step sign-in on, using the code of the previous step.
pub(crate) async fn enrol(server: &Server, token: &str) -> Account {
    let start = post(server, "/auth/two-factor/setup", token, json!({ "password": PASSWORD })).await.ok();
    let secret = start["secret"].as_str().unwrap().to_owned();
    settle().await;
    let spent = step() - 1;
    let body = json!({ "code": code_at(&secret, spent) });
    let done = post(server, "/auth/two-factor/confirm", token, body).await.ok();
    let recovery = done["codes"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_owned()).collect();
    Account { secret, recovery, token: token.to_owned(), spent }
}

async fn sign_in(server: &Server, name: &str, code: &str) -> Reply {
    let body = json!({ "username": name, "password": PASSWORD, "code": code, "token_delivery": "body" });
    post(server, "/auth/login", "", body).await
}

async fn app_sign_in(server: &Server, name: &str, password: &str) -> Reply {
    server.app(Method::POST, "/login", "", Some(json!({ "username": name, "password": password }))).await
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|part| part == needle)
}

#[tokio::test]
async fn it_is_set_up_with_a_code_and_then_asked_for() {
    let server = Server::new().await;
    let listener = server.user("ann", &[], false).await;
    let elsewhere = server.login("ann", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();

    post(&server, "/auth/two-factor/setup", &listener, json!({ "password": "not it at all" }))
        .await
        .fails(422, "wrong_password");
    let start =
        post(&server, "/auth/two-factor/setup", &listener, json!({ "password": PASSWORD })).await.ok();
    let secret = start["secret"].as_str().unwrap().to_owned();
    assert_eq!(secret.len(), 32);
    assert!(start["uri"].as_str().unwrap().starts_with("otpauth://totp/Shelfphonic:ann?secret="));
    let size = start["qr_size"].as_u64().unwrap();
    assert!(size >= 21 && start["qr_path"].as_str().unwrap().starts_with('M'));
    // Nothing changes until a code is confirmed.
    server.login("ann", PASSWORD).await.ok();
    settle().await;
    post(&server, "/auth/two-factor/confirm", &listener, json!({ "code": wrong(&secret) }))
        .await
        .fails(422, "wrong_code");
    let confirmed = step() - 1;
    let body = json!({ "code": code_at(&secret, confirmed) });
    let codes = post(&server, "/auth/two-factor/confirm", &listener, body).await.ok();
    assert_eq!(codes["codes"].as_array().unwrap().len(), 10);
    post(&server, "/auth/two-factor/setup", &listener, json!({ "password": PASSWORD }))
        .await
        .fails(409, "two_factor_on");

    // Other devices signed in with a password alone are signed out; this one stays.
    server.send(Method::GET, "/auth/me", &elsewhere, None).await.fails(401, "unauthorized");
    let status = server.send(Method::GET, "/auth/two-factor", &listener, None).await.ok();
    assert_eq!(status, json!({ "enabled": true, "recovery_codes_left": 10 }));
    let people = server.get("/users").await.ok();
    let on: Vec<_> = people.as_array().unwrap().iter().map(|u| u["two_factor"].as_bool().unwrap()).collect();
    assert_eq!(on, [false, true]);

    server.login("ann", PASSWORD).await.fails(401, "code_required");
    server.login("ann", "wrong password here").await.fails(401, "bad_credentials");
    sign_in(&server, "ann", &wrong(&secret)).await.fails(401, "wrong_code");
    // The code that confirmed the setup is spent.
    sign_in(&server, "ann", &code_at(&secret, confirmed)).await.fails(401, "wrong_code");
    let signed_in = step();
    let used = code_at(&secret, signed_in);
    sign_in(&server, "ann", &used).await.ok();
    sign_in(&server, "ann", &used).await.fails(401, "wrong_code");
    // Nor do earlier ones work after it.
    sign_in(&server, "ann", &code_at(&secret, signed_in - 1)).await.fails(401, "wrong_code");
    sign_in(&server, "ann", &code(&secret, 1)).await.ok();
}

#[tokio::test]
async fn turning_it_on_takes_away_app_passwords_made_before() {
    let server = Server::new().await;
    let token = server.user("ann", &[], true).await;
    let body = json!({ "name": "Reader", "current_password": PASSWORD });
    post(&server, "/auth/app-passwords", &token, body).await.ok();
    enrol(&server, &token).await;
    let left = server.send(Method::GET, "/auth/app-passwords", &token, None).await.ok();
    assert!(left.as_array().unwrap().is_empty(), "{left}");
}

#[tokio::test]
async fn the_database_holds_neither_the_secret_nor_the_recovery_codes() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    let copy = server.data().join("copy.db");
    server.inner.db.backup(&copy).await.unwrap();
    let bytes = std::fs::read(&copy).unwrap();
    assert!(!contains(&bytes, account.secret.as_bytes()));
    for code in &account.recovery {
        assert!(!contains(&bytes, code.as_bytes()));
        assert!(!contains(&bytes, code.replace('-', "").as_bytes()));
    }
}

#[tokio::test]
async fn each_recovery_code_works_once() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    let first = &account.recovery[0];
    // Typed as shown, or without the dashes, in either case.
    sign_in(&server, "admin", &first.to_uppercase()).await.ok();
    sign_in(&server, "admin", first).await.fails(401, "wrong_code");
    sign_in(&server, "admin", &account.recovery[1].replace('-', " ")).await.ok();
    let status = server.send(Method::GET, "/auth/two-factor", &account.token, None).await.ok();
    assert_eq!(status["recovery_codes_left"], 8);

    let proof = json!({ "password": PASSWORD, "code": account.recovery[2] });
    let renewed = post(&server, "/auth/two-factor/recovery-codes", &account.token, proof).await.ok();
    sign_in(&server, "admin", &account.recovery[3]).await.fails(401, "wrong_code");
    sign_in(&server, "admin", renewed["codes"][0].as_str().unwrap()).await.ok();
}

#[tokio::test]
async fn guessing_codes_locks_them_but_not_recovery_codes() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    for _ in 0..5 {
        sign_in(&server, "admin", &wrong(&account.secret)).await.fails(401, "wrong_code");
    }
    sign_in(&server, "admin", &code(&account.secret, 0)).await.fails(429, "too_many_codes");
    // Restarting the server does not clear it.
    let server = server.restart(|_| {}).await;
    sign_in(&server, "admin", &code(&account.secret, 0)).await.fails(429, "too_many_codes");
    sign_in(&server, "admin", &account.recovery[0]).await.ok();
    settle().await;
    sign_in(&server, "admin", &code(&account.secret, 1)).await.ok();
}

#[tokio::test]
async fn turning_it_off_takes_the_password_and_a_code() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    let off = |password: &str, code: String| {
        let body = json!({ "password": password, "code": code });
        post(&server, "/auth/two-factor/disable", &account.token, body)
    };
    off("not my password", account.recovery[0].clone()).await.fails(422, "wrong_password");
    off(PASSWORD, wrong(&account.secret)).await.fails(422, "wrong_code");
    let own = server.get("/auth/me").await.ok()["id"].as_str().unwrap().to_owned();
    // An administrator can't skip that for their own account.
    server.delete(&format!("/users/{own}/two-factor")).await.fails(409, "own_two_factor");
    settle().await;
    let answer = off(PASSWORD, code(&account.secret, 0)).await;
    assert_eq!(answer.status.as_u16(), 204);
    server.login("admin", PASSWORD).await.ok();
    off(PASSWORD, account.recovery[1].clone()).await.fails(409, "two_factor_off");
}

#[tokio::test]
async fn an_administrator_can_reset_a_lost_authenticator() {
    let server = Server::new().await;
    let listener = server.user("ann", &[], false).await;
    let id =
        server.send(Method::GET, "/auth/me", &listener, None).await.ok()["id"].as_str().unwrap().to_owned();
    let path = format!("/users/{id}/two-factor");
    server.delete(&path).await.fails(404, "two_factor_off");
    let account = enrol(&server, &listener).await;
    server.send(Method::DELETE, &path, &account.token, None).await.fails(403, "forbidden");
    assert_eq!(server.delete(&path).await.status.as_u16(), 204);
    server.send(Method::GET, "/auth/me", &account.token, None).await.fails(401, "unauthorized");
    server.login("ann", PASSWORD).await.ok();
}

#[tokio::test]
async fn apps_cannot_sign_in_without_the_code() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    let refused = app_sign_in(&server, "admin", PASSWORD).await;
    assert_eq!(refused.status.as_u16(), 401);
    assert!(String::from_utf8_lossy(&refused.bytes).contains("two-step sign-in"));
    // A recovery code is not accepted here, and neither is a wrong or spent code.
    for tail in [account.recovery[0].clone(), wrong(&account.secret), code_at(&account.secret, account.spent)]
    {
        let reply = app_sign_in(&server, "admin", &format!("{PASSWORD}{tail}")).await;
        assert_eq!(reply.status.as_u16(), 401, "{tail}");
    }
    let typed = format!("{PASSWORD}{}", code(&account.secret, 0));
    assert!(app_sign_in(&server, "admin", &typed).await.ok()["user"]["accessToken"].is_string());
    assert_eq!(app_sign_in(&server, "admin", &typed).await.status.as_u16(), 401);
}

#[tokio::test]
async fn apps_sign_in_as_before_without_two_step_even_with_digits_in_the_password() {
    let server = Server::new().await;
    server.user("ann", &[], false).await;
    app_sign_in(&server, "ann", PASSWORD).await.ok();
    server
        .post(
            "/users",
            json!({ "username": "bo", "password": "library 2024 123456", "role": "user",
                    "can_download": false, "can_edit": false, "all_libraries": true }),
        )
        .await
        .ok();
    app_sign_in(&server, "bo", "library 2024 123456").await.ok();
    assert_eq!(app_sign_in(&server, "bo", "library 2024 ").await.status.as_u16(), 401);
}

#[tokio::test]
async fn without_the_key_file_only_recovery_codes_work() {
    let server = Server::new().await;
    let account = enrol(&server, &server.admin.clone()).await;
    std::fs::remove_file(server.data().join("secrets.key")).unwrap();
    let server = server.restart(|_| {}).await;
    settle().await;
    sign_in(&server, "admin", &code(&account.secret, 0)).await.fails(503, "two_factor_unreadable");
    server.login("admin", PASSWORD).await.fails(401, "code_required");
    sign_in(&server, "admin", &account.recovery[0]).await.ok();
}

#[tokio::test]
async fn the_command_line_resets_it_as_a_last_resort() {
    let server = Server::new().await;
    enrol(&server, &server.admin.clone()).await;
    let run = |name: &str| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_shelfphonic"));
        command.args(["reset-two-factor", name, "--data-dir"]).arg(server.data());
        if let Some(url) = server.database_url() {
            command.env("SHELFPHONIC_DATABASE_URL", url);
        }
        command.output().unwrap()
    };
    assert!(!run("nobody").status.success());
    let done = run("admin");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    server.get("/auth/me").await.fails(401, "unauthorized");
    server.login("admin", PASSWORD).await.ok();
    assert!(String::from_utf8_lossy(&run("admin").stdout).contains("Nothing changed"));
}

/// A server that asks administrators for a second step, with its first one set up.
async fn strict() -> Server {
    let server = Server::fresh(|config| config.require_admin_two_factor = true).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = post(&server, "/setup", "", body).await.ok();
    assert_eq!(
        (&session["user"]["role"], &session["user"]["needs_two_factor"]),
        (&json!("user"), &json!(true))
    );
    let mut server = server;
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    server
}

#[tokio::test]
async fn a_server_can_ask_administrators_for_a_second_step_before_they_administer() {
    let server = strict().await;
    let me = server.get("/auth/me").await.ok();
    assert_eq!(
        (&me["role"], &me["can_edit"], &me["can_download"]),
        // What the account was granted to read and take stays; changing shared things does not.
        (&json!("user"), &json!(false), &json!(true))
    );
    for path in ["/users", "/system", "/jobs"] {
        server.get(path).await.fails(403, "two_factor_needed");
    }
    server
        .post("/libraries", json!({ "name": "x", "paths": [server.media("x")] }))
        .await
        .fails(403, "two_factor_needed");
    // Apps are no way round it.
    let app = app_sign_in(&server, "admin", PASSWORD).await.ok();
    assert_eq!(app["user"]["type"], "user");

    // Turning it on is open to them, and is all it takes.
    let admin = enrol(&server, &server.admin).await;
    let me = server.get("/auth/me").await.ok();
    assert_eq!((&me["role"], &me["needs_two_factor"]), (&json!("admin"), &json!(false)));
    server.get("/users").await.ok();

    // Someone who is no administrator is not asked, and is refused as before.
    let reader = server.user("ann", &[], false).await;
    let me = server.send(Method::GET, "/auth/me", &reader, None).await.ok();
    assert_eq!(me["needs_two_factor"], false);
    server.send(Method::GET, "/users", &reader, None).await.fails(403, "forbidden");

    // Turning it off takes the powers away again at once.
    let body = json!({ "password": PASSWORD, "code": code(&admin.secret, 0) });
    assert_eq!(post(&server, "/auth/two-factor/disable", &server.admin, body).await.status, 204);
    server.get("/users").await.fails(403, "two_factor_needed");
}
