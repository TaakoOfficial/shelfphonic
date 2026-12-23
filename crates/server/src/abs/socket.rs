//! Just enough of Socket.IO (protocol 5 over Engine.IO 4) to tell an open app that its
//! owner moved on in a book somewhere else. Everything travels over a WebSocket. Clients
//! that begin with a plain request are answered so that they upgrade at once; staying on
//! plain requests is not supported.

use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, interval_at};

use super::{Shared, account, shape};
use crate::auth::Viewer;
use crate::{db, progress};

const PING_EVERY: Duration = Duration::from_secs(25);
/// An app may need to renew its token first, so it gets a while to introduce itself.
const SIGN_IN_WITHIN: Duration = Duration::from_secs(60);

// Engine.IO packet types, then Socket.IO ones inside a message.
const OPEN: &str = "0";
const PING: &str = "2";
const PONG: &str = "3";
const CONNECT: &str = "40";
const DISCONNECT: &str = "41";
const EVENT: &str = "42";

#[derive(Deserialize)]
pub struct Handshake {
    #[serde(rename = "EIO")]
    version: Option<String>,
    transport: Option<String>,
    sid: Option<String>,
}

pub async fn connect(
    State(app): State<Shared>,
    Query(query): Query<Handshake>,
    upgrade: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    match (query.version.as_deref(), query.transport.as_deref(), upgrade) {
        (Some("4"), Some("polling"), _) if query.sid.is_none() => hello(&["websocket"]).into_response(),
        (Some("4"), Some("websocket"), Ok(upgrade)) => {
            let upgrading = query.sid.is_some();
            upgrade.max_message_size(16 * 1024).on_upgrade(async move |socket| {
                // An error here only means that the app went away.
                let _ = converse(app, socket, upgrading).await;
            })
        }
        _ => (StatusCode::BAD_REQUEST, "Only WebSocket connections are supported.").into_response(),
    }
}

/// Greets a client. The id is made up on the spot: nothing is kept until it signs in.
fn hello(upgrades: &[&str]) -> String {
    let hello = json!({
        "sid": db::new_id(), "upgrades": upgrades, "pingInterval": PING_EVERY.as_millis(),
        "pingTimeout": 20_000, "maxPayload": 16 * 1024,
    });
    format!("{OPEN}{hello}")
}

fn event(name: &str, data: &Value) -> Message {
    Message::text(format!("{EVENT}{}", json!([name, data])))
}

async fn converse(app: Shared, mut socket: WebSocket, upgrading: bool) -> Result<(), axum::Error> {
    // A client that began with a plain request has had its greeting.
    if !upgrading {
        socket.send(Message::text(hello(&[]))).await?;
    }

    let mut changes = app.changes();
    let mut viewer: Option<Viewer> = None;
    let mut heard = true;
    let mut ping = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let sign_in_by = tokio::time::sleep(SIGN_IN_WITHIN);
    tokio::pin!(sign_in_by);
    loop {
        tokio::select! {
            message = socket.recv() => {
                heard = true;
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => return Err(error),
                };
                match text.as_str() {
                    PONG => {}
                    "2probe" => socket.send(Message::text("3probe")).await?,
                    DISCONNECT | "1" => return Ok(()),
                    text if text.starts_with(CONNECT) => {
                        let sid = json!({ "sid": db::new_id() });
                        socket.send(Message::text(format!("{CONNECT}{sid}"))).await?;
                    }
                    text => {
                        if let Some(token) = sign_in(text) {
                            viewer = app.auth.authenticate(&token).await.ok();
                            let answer = match &viewer {
                                Some(viewer) => event("init", &greeting(&app, viewer).await),
                                None => event("auth_failed", &json!({ "message": "Sign in to continue." })),
                            };
                            socket.send(answer).await?;
                        }
                    }
                }
            }
            change = changes.recv() => {
                let change = match change {
                    Ok(change) => change,
                    // Missing a few updates is harmless; the app reads its state on opening.
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return Ok(()),
                };
                let Some(viewer) = viewer.as_ref().filter(|v| v.user_id == change.user_id) else { continue };
                let Ok(entries) = progress::entries(&app.db, viewer, Some(&change.edition_id)).await else {
                    continue;
                };
                if let Some(entry) = entries.first() {
                    let update = json!({
                        "id": entry.edition_id,
                        "sessionId": change.listening_session,
                        "deviceDescription": "",
                        "data": shape::progress(&viewer.user_id, entry),
                    });
                    socket.send(event("user_item_progress_updated", &update)).await?;
                }
            }
            _ = ping.tick() => {
                if !std::mem::take(&mut heard) {
                    return Ok(());
                }
                // Signing a device out must also silence it here.
                if let Some(known) = &viewer {
                    viewer = app.auth.viewer_of(&known.session_id).await.ok().flatten();
                    if viewer.is_none() {
                        return Ok(());
                    }
                }
                socket.send(Message::text(PING)).await?;
            }
            () = &mut sign_in_by, if viewer.is_none() => return Ok(()),
        }
    }
}

/// The token in `42["auth","<token>"]`.
fn sign_in(text: &str) -> Option<String> {
    let (name, token): (String, String) = serde_json::from_str(text.strip_prefix(EVENT)?).ok()?;
    (name == "auth").then_some(token)
}

async fn greeting(app: &Shared, viewer: &Viewer) -> Value {
    let user = account::user(app, viewer).await.unwrap_or(Value::Null);
    json!({ "userId": viewer.user_id, "username": viewer.username, "user": user })
}

#[cfg(test)]
mod tests {
    use super::sign_in;

    #[test]
    fn reads_only_the_sign_in_event() {
        assert_eq!(sign_in(r#"42["auth","abc"]"#).as_deref(), Some("abc"));
        for other in [r#"42["other","abc"]"#, r#"42["auth"]"#, r#"42["auth",{"a":1}]"#, "42", "junk"] {
            assert_eq!(sign_in(other), None, "{other}");
        }
    }
}
