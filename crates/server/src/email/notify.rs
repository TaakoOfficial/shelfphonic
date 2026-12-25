//! Tells people by mail about what they asked to be told. Only to an address they confirmed,
//! and only while their account is usable.

use crate::db;
use crate::db::QueryBuilder;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use super::{Letter, message, on, public_address};
use crate::App;
use crate::db::{Db, now_ms};
use crate::error::Result;

/// Episodes older than this aren't news, whatever a feed says about them.
const NEW_FOR_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// Episodes named in one letter.
const NAMED: usize = 10;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, FromRow, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationPreferences {
    /// A request of yours for a book was answered.
    pub request_answered: bool,
    /// A podcast on this server has new episodes.
    pub new_episodes: bool,
}

pub async fn preferences(db: &Db, user_id: &str) -> Result<NotificationPreferences> {
    Ok(db::query_as("SELECT request_answered, new_episodes FROM notification_preferences WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(&db.read)
        .await?
        .unwrap_or_default())
}

pub async fn set_preferences(db: &Db, user_id: &str, wanted: NotificationPreferences) -> Result<()> {
    db::query(
        "INSERT INTO notification_preferences (user_id, request_answered, new_episodes)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET request_answered = ?2, new_episodes = ?3",
    )
    .bind(user_id)
    .bind(wanted.request_answered)
    .bind(wanted.new_episodes)
    .execute(&db.write)
    .await?;
    Ok(())
}

fn footer(app: &App) -> String {
    let settings =
        public_address(app).map(|address| format!(" at {address}/settings/email")).unwrap_or_default();
    format!("\nYou asked to be told about this. To stop, change your email settings{settings}.\n")
}

async fn send(app: &App, user_id: &str, kind: &'static str, to: String, subject: String, body: String) {
    if app.mail.allows_notice(user_id) {
        app.mail
            .post(Letter { kind, to, subject, text: body + &footer(app), user_id: user_id.to_owned() })
            .await;
    }
}

async fn answered(app: &App, answerer: &str, request_id: &str) -> Result<()> {
    if !on(app).await? {
        return Ok(());
    }
    let found: Option<(String, String, String, String, Option<String>)> = db::query_as(
        "SELECT r.user_id, e.address, r.title, r.state, r.reason
         FROM book_requests r
         JOIN usable_accounts u ON u.id = r.user_id
         JOIN account_emails e ON e.user_id = r.user_id AND e.address IS NOT NULL
         JOIN notification_preferences p ON p.user_id = r.user_id AND p.request_answered
         WHERE r.id = ? AND r.user_id <> ?",
    )
    .bind(request_id)
    .bind(answerer)
    .fetch_optional(&app.db.read)
    .await?;
    let Some((user_id, to, title, state, reason)) = found else { return Ok(()) };
    let title = message::line(&title);
    let body = match reason {
        Some(reason) if state == "declined" => {
            format!("Your request for \"{title}\" was declined.\n\nThe reason given:\n{reason}\n")
        }
        _ => format!("Your request for \"{title}\" was fulfilled.\n"),
    };
    send(app, &user_id, "request answered", to, format!("Your request for {title}"), body).await;
    Ok(())
}

/// Tells whoever asked for a book that it was answered, unless they answered it themselves.
pub async fn request_answered(app: &App, answerer: &str, request_id: &str) {
    if let Err(error) = answered(app, answerer, request_id).await {
        tracing::error!(%error, "cannot tell anyone about an answered request");
    }
}

async fn episodes(app: &App, podcast_id: &str, ids: &[String]) -> Result<()> {
    if ids.is_empty() || !on(app).await? {
        return Ok(());
    }
    let mut query = QueryBuilder::new("SELECT title FROM episodes WHERE podcast_id = ");
    query.push_bind(podcast_id.to_owned()).push(" AND published_at >= ").push_bind(now_ms() - NEW_FOR_MS);
    query.push(" AND id IN (");
    let mut list = query.separated(", ");
    for id in ids.iter().take(500) {
        list.push_bind(id.clone());
    }
    query.push(") ORDER BY published_at DESC, id");
    let titles: Vec<String> = query.build_query_scalar().fetch_all(&app.db.read).await?;
    if titles.is_empty() {
        return Ok(());
    }
    let podcast: String = db::query_scalar("SELECT title FROM podcasts WHERE id = ?")
        .bind(podcast_id)
        .fetch_one(&app.db.read)
        .await?;
    let podcast = message::line(&podcast);
    let mut body = format!("New in {podcast}:\n\n");
    for title in titles.iter().take(NAMED) {
        body.push_str(&format!("- {}\n", message::line(title)));
    }
    if titles.len() > NAMED {
        body.push_str(&format!("- and {} more\n", titles.len() - NAMED));
    }
    if let Some(address) = public_address(app) {
        body.push_str(&format!("\n{address}/podcasts/{podcast_id}\n"));
    }
    let people: Vec<(String, String)> = db::query_as(
        "SELECT u.id, e.address FROM usable_accounts u
         JOIN account_emails e ON e.user_id = u.id AND e.address IS NOT NULL
         JOIN notification_preferences p ON p.user_id = u.id AND p.new_episodes",
    )
    .fetch_all(&app.db.read)
    .await?;
    for (user_id, to) in people {
        let subject = format!("New episodes of {podcast}");
        send(app, &user_id, "new episodes", to, subject, body.clone()).await;
    }
    Ok(())
}

/// Tells those who asked about episodes that a reading of a feed brought.
pub async fn new_episodes(app: &App, podcast_id: &str, ids: &[String]) {
    if let Err(error) = episodes(app, podcast_id, ids).await {
        tracing::error!(%error, "cannot tell anyone about new episodes");
    }
}
