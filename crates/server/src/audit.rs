use crate::auth::extract::ClientInfo;
use crate::db;
use crate::db::{Db, new_id, now_ms};

/// Appends to the audit log. Failure is logged but never blocks the action itself.
pub async fn record(
    db: &Db,
    actor: Option<(&str, &str)>,
    action: &str,
    target: Option<&str>,
    client: Option<&ClientInfo>,
) {
    let result = db::query(
        "INSERT INTO audit_log (id, at, actor_id, actor_name, action, target, ip)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(new_id())
    .bind(now_ms())
    .bind(actor.map(|a| a.0))
    .bind(actor.map(|a| a.1))
    .bind(action)
    .bind(target)
    .bind(client.map(|c| c.ip.to_string()))
    .execute(&db.write)
    .await;
    if let Err(error) = result {
        tracing::error!(%error, action, "could not write the audit log");
    }
}
