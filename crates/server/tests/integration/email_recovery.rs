//! Confirming an address and recovering a password through it, mostly by trying to abuse it.

use shelfphonic_server::db;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::mail_server::{MailServer, with_mail};
use crate::support::{PASSWORD, Reply, Server};
use crate::two_factor::{code, enrol, settle};

const NEW: &str = "another good passphrase";

pub(crate) async fn confirm_address(server: &Server, mail: &MailServer, token: &str, address: &str) {
    let before = mail.mail_to(address).len();
    let body = json!({ "address": address, "current_password": PASSWORD });
    server.send(Method::PUT, "/auth/email", token, Some(body)).await.ok();
    let letters = mail.wait(address, before + 1).await;
    let body = json!({ "code": letters[before].code() });
    let confirmed = server.send(Method::POST, "/auth/email/confirm", token, Some(body)).await.ok();
    assert_eq!(confirmed["address"], address);
}

async fn ask(server: &Server, identifier: &str) -> Reply {
    server.send(Method::POST, "/auth/recovery", "", Some(json!({ "identifier": identifier }))).await
}

async fn reset(server: &Server, token: &str, password: &str, code: Option<&str>) -> Reply {
    let body = json!({ "token": token, "new_password": password, "code": code });
    server.send(Method::POST, "/auth/recovery/reset", "", Some(body)).await
}

/// Asks for a link and returns its token.
async fn link(server: &Server, mail: &MailServer, address: &str) -> String {
    let before = mail.mail_to(address).len();
    assert_eq!(ask(server, address).await.status, StatusCode::ACCEPTED);
    mail.wait(address, before + 1).await[before].link_token()
}

async fn run(server: &Server, sql: &str) {
    db::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(&server.inner.db.write).await.unwrap();
}

async fn with_ada() -> (Server, MailServer, String) {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    confirm_address(&server, &mail, &ada, "ada@example.com").await;
    (server, mail, ada)
}

async fn user_id(server: &Server, name: &str) -> String {
    let users = server.get("/users").await.ok();
    let found = users.as_array().unwrap().iter().find(|u| u["username"] == name).unwrap();
    found["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_address_counts_only_with_the_password_and_its_code() {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    let put = |address: &str, password: &str| {
        let body = json!({ "address": address, "current_password": password });
        server.send(Method::PUT, "/auth/email", &ada, Some(body))
    };
    let confirm =
        |code: &str| server.send(Method::POST, "/auth/email/confirm", &ada, Some(json!({ "code": code })));
    put("ada@example.com", "not the password").await.fails(422, "wrong_password");
    put("ada@example.com\r\nBcc: e@x.com", PASSWORD).await.fails(422, "invalid_email_address");
    confirm("00000000").await.fails(422, "code_expired");

    let status = put("ada@example.com", PASSWORD).await.ok();
    assert_eq!((&status["address"], &status["pending"]), (&Value::Null, &json!("ada@example.com")));
    let sent = mail.wait("ada@example.com", 1).await[0].code();
    let stored: String = db::query_scalar("SELECT code_hash FROM account_emails")
        .fetch_one(&server.inner.db.read)
        .await
        .unwrap();
    assert_ne!(stored, sent);
    for _ in 0..5 {
        confirm("aaaaaaaa").await.fails(422, "wrong_code");
    }
    // Too many guesses: even the right code is no good now.
    confirm(&sent).await.fails(422, "code_expired");

    // Only so many mails in an hour.
    for _ in 0..4 {
        put("ada@example.com", PASSWORD).await.ok();
    }
    put("ada@example.com", PASSWORD).await.fails(429, "too_many_codes_sent");
    run(&server, "UPDATE account_emails SET sent_since = 0").await;
    // Every code asked for so far, so that the next one read is the next one sent.
    mail.wait("ada@example.com", 5).await;

    confirm_address(&server, &mail, &ada, "ada@example.com").await;
    // Changing it tells the old address, and removing it needs the password.
    confirm_address(&server, &mail, &ada, "new@example.com").await;
    let told = mail.wait("ada@example.com", 7).await;
    assert!(told.iter().any(|m| m.headers().contains("address was changed")), "{told:?}");
    let remove = |password: &str| {
        server.send(Method::POST, "/auth/email/remove", &ada, Some(json!({ "current_password": password })))
    };
    remove("nope").await.fails(422, "wrong_password");
    assert_eq!(remove(PASSWORD).await.status, StatusCode::NO_CONTENT);
    let status = server.send(Method::GET, "/auth/email", &ada, None).await.ok();
    assert_eq!(status["address"], Value::Null);

    // A key reaches none of it.
    let made = json!({ "name": "script", "current_password": PASSWORD });
    let key = server.send(Method::POST, "/auth/api-keys", &ada, Some(made)).await.ok();
    let key = key["key"].as_str().unwrap().to_owned();
    server.send(Method::GET, "/auth/email", &key, None).await.fails(403, "api_key_not_allowed");
}

#[tokio::test]
async fn the_answer_is_the_same_for_anyone_and_links_go_only_where_they_may() {
    let (server, mail, _) = with_ada().await;
    server.user("bob", &[], false).await;
    let known = ask(&server, "ada").await;
    let unknown = ask(&server, "nobody").await;
    let without = ask(&server, "bob").await;
    let by_address = ask(&server, "ADA@example.com").await;
    for reply in [&known, &unknown, &without, &by_address] {
        assert_eq!(reply.status, StatusCode::ACCEPTED);
        assert!(reply.bytes.is_empty());
    }
    mail.wait("ada@example.com", 3).await;
    assert_eq!(mail.mail().len(), 3, "the confirmation and two links");

    // Three an hour, silently.
    for _ in 0..4 {
        assert_eq!(ask(&server, "ada").await.status, StatusCode::ACCEPTED);
    }
    mail.wait("ada@example.com", 4).await;
    assert_eq!(mail.settled("ada@example.com").await, 4);

    // And one client may only ask so often.
    for _ in 0..22 {
        ask(&server, "nobody").await;
    }
    ask(&server, "nobody").await.fails(429, "too_many_recoveries");
}

#[tokio::test]
async fn a_link_works_once_and_shuts_everything_else_out() {
    let (server, mail, ada) = with_ada().await;
    let made = json!({ "name": "script", "current_password": PASSWORD });
    server.send(Method::POST, "/auth/api-keys", &ada, Some(made)).await.ok();
    let older = link(&server, &mail, "ada@example.com").await;
    let token = link(&server, &mail, "ada@example.com").await;
    let stored: Vec<String> = db::query_scalar("SELECT token_hash FROM password_resets")
        .fetch_all(&server.inner.db.read)
        .await
        .unwrap();
    assert!(!stored.contains(&token) && !stored.contains(&older));
    // Never in the path or the query, which servers log.
    assert!(mail.mail_to("ada@example.com")[1].text().contains("https://books.example.com/reset-password#"));

    // A password that is refused uses nothing up.
    reset(&server, &token, "short", None).await.fails(422, "weak_password");
    assert_eq!(reset(&server, &token, NEW, None).await.status, StatusCode::NO_CONTENT);
    reset(&server, &token, NEW, None).await.fails(422, "invalid_link");
    reset(&server, &older, NEW, None).await.fails(422, "invalid_link");
    reset(&server, "made-up", NEW, None).await.fails(422, "invalid_link");

    server.send(Method::GET, "/auth/me", &ada, None).await.fails(401, "unauthorized");
    server.login("ada", PASSWORD).await.fails(401, "bad_credentials");
    server.login("ada", NEW).await.ok();
    let keys: i64 =
        db::query_scalar("SELECT COUNT(*) FROM api_keys").fetch_one(&server.inner.db.read).await.unwrap();
    assert_eq!(keys, 0);
    let letters = mail.wait("ada@example.com", 4).await;
    assert!(letters.iter().any(|m| m.headers().contains("password was changed")));
}

#[tokio::test]
async fn a_reset_removes_passkeys_and_provider_links_added_with_the_password_alone() {
    let (server, mail, _) = with_ada().await;
    let id = user_id(&server, "ada").await;
    // A literal byte, which the two databases write differently.
    let zero_byte = if server.inner.db.is_postgres() { "'\\x00'" } else { "x'00'" };
    run(
        &server,
        &format!(
            "INSERT INTO passkeys (id, user_id, name, credential_id, credential, created_at)\
         VALUES ('k', '{id}', 'theirs', {zero_byte}, '{{}}', 0)"
        ),
    )
    .await;
    run(
        &server,
        &format!(
            "INSERT INTO oidc_links (user_id, issuer, subject, shown_as, created_at)\
         VALUES ('{id}', 'i', 's', 'theirs', 0)"
        ),
    )
    .await;
    let token = link(&server, &mail, "ada@example.com").await;
    assert_eq!(reset(&server, &token, NEW, None).await.status, StatusCode::NO_CONTENT);
    for table in ["passkeys", "oidc_links"] {
        let left: i64 = db::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap();
        assert_eq!(left, 0, "{table}");
    }
}

#[tokio::test]
async fn changing_your_password_keeps_the_address_only_if_you_say_so() {
    let (server, _mail, ada) = with_ada().await;
    let change = |current: &str, new: &str, keep: bool| json!({ "current_password": current, "new_password": new, "keep_email": keep });
    let count = "SELECT COUNT(*) FROM account_emails";
    for (body, left) in [(change(PASSWORD, NEW, true), 1), (change(NEW, PASSWORD, false), 0)] {
        let done = server.send(Method::POST, "/auth/password", &ada, Some(body)).await;
        assert_eq!(done.status, StatusCode::NO_CONTENT);
        let addresses: i64 = db::query_scalar(count).fetch_one(&server.inner.db.read).await.unwrap();
        assert_eq!(addresses, left);
    }
}

#[tokio::test]
async fn old_disabled_expired_and_reset_accounts_get_nothing() {
    let (server, mail, _) = with_ada().await;
    let id = user_id(&server, "ada").await;
    let old = link(&server, &mail, "ada@example.com").await;
    run(&server, "UPDATE password_resets SET expires_at = 1").await;
    reset(&server, &old, NEW, None).await.fails(422, "invalid_link");

    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    for (off, on) in [
        (json!({ "is_active": false }), json!({ "is_active": true })),
        (json!({ "expires_at": now - 1000 }), json!({ "expires_at": null })),
    ] {
        run(&server, "UPDATE password_resets SET created_at = 0").await;
        let token = link(&server, &mail, "ada@example.com").await;
        server.patch(&format!("/users/{id}"), off.clone()).await.ok();
        reset(&server, &token, NEW, None).await.fails(422, "invalid_link");
        let before = mail.mail_to("ada@example.com").len();
        assert_eq!(ask(&server, "ada").await.status, StatusCode::ACCEPTED);
        assert_eq!(mail.settled("ada@example.com").await, before, "{off}");
        server.patch(&format!("/users/{id}"), on).await.ok();
    }

    // An administrator who sets the password shuts out the address too.
    run(&server, "UPDATE password_resets SET created_at = 0").await;
    let token = link(&server, &mail, "ada@example.com").await;
    server.patch(&format!("/users/{id}"), json!({ "password": "set by the administrator" })).await.ok();
    reset(&server, &token, NEW, None).await.fails(422, "invalid_link");
    let addresses: i64 = db::query_scalar("SELECT COUNT(*) FROM account_emails")
        .fetch_one(&server.inner.db.read)
        .await
        .unwrap();
    assert_eq!(addresses, 0);
}

#[tokio::test]
async fn two_step_sign_in_is_asked_for_at_reset_too() {
    let (server, mail, ada) = with_ada().await;
    let account = enrol(&server, &ada).await;
    let token = link(&server, &mail, "ada@example.com").await;
    reset(&server, &token, NEW, None).await.fails(422, "code_needed");
    reset(&server, &token, NEW, Some("000000-not")).await.fails(422, "wrong_code");
    settle().await;
    let typed = code(&account.secret, 0);
    assert_eq!(reset(&server, &token, NEW, Some(&typed)).await.status, StatusCode::NO_CONTENT);
    // Still asked for when signing in: the link does not sign anyone in.
    server.login("ada", NEW).await.fails(401, "code_required");
}

#[tokio::test]
async fn there_is_no_recovery_without_mail_and_a_public_address() {
    let server = Server::new().await;
    ask(&server, "admin").await.fails(409, "recovery_unavailable");
    reset(&server, "x", NEW, None).await.fails(409, "recovery_unavailable");
    let methods = server.send(Method::GET, "/auth/methods", "", None).await.ok();
    assert_eq!(methods["password_reset"], false);
    let body = json!({ "address": "a@example.com", "current_password": PASSWORD });
    server.put("/auth/email", body).await.fails(409, "email_not_set_up");

    let (server, mail) = with_mail().await;
    let methods = server.send(Method::GET, "/auth/methods", "", None).await.ok();
    assert_eq!(methods["password_reset"], true);
    let mut off = mail.settings();
    off["enabled"] = json!(false);
    server.put("/email", off).await.ok();
    ask(&server, "admin").await.fails(409, "recovery_unavailable");
}

#[tokio::test]
async fn a_waiting_link_goes_with_the_account_it_is_for() {
    let (server, mail, _) = with_ada().await;
    let waiting = || async {
        db::query_scalar::<i64>("SELECT COUNT(*) FROM outgoing_letters")
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap()
    };
    // Turned away for now, so the letter stays.
    mail.answers(&["451 later"; 3]);
    assert_eq!(ask(&server, "ada@example.com").await.status, StatusCode::ACCEPTED);
    for _ in 0..100 {
        if waiting().await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(waiting().await, 1);
    let id = user_id(&server, "ada").await;
    assert_eq!(server.delete(&format!("/users/{id}")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(waiting().await, 0);
}
