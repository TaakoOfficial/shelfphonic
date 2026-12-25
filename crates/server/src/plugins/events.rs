//! Telling plugins what happened, running automations, and doing the few things they may ask
//! for in reply.

use crate::db;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use utoipa::ToSchema;

use super::{CALL_WITHIN, Kind, MAX_ANSWER, Permission, Plugins, lock};
use crate::App;
use crate::audit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};

/// Events waiting for one plugin.
const WAITING: usize = 100;
/// Waits before the second and third attempts.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
/// Things one reply may ask for.
const MAX_ACTIONS: usize = 20;
/// A plugin has one library scanned at most this often, so that a scan that tells it about a
/// scan can't go round for ever.
const SCAN_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
const TICK: Duration = Duration::from_secs(30);

/// One event to be told to one plugin.
pub(super) struct Job {
    permission: Permission,
    input: Value,
}

#[derive(Debug, Default, Deserialize)]
struct Reply {
    #[serde(default)]
    actions: Vec<Value>,
}

/// What became of the actions a plugin asked for.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct RunReport {
    /// Libraries that are now being scanned.
    pub scanned: Vec<String>,
    /// What was asked for and not done, and why.
    pub refused: Vec<String>,
}

/// Queues an event for every plugin that may be told of it. Never waits for a plugin.
pub async fn deliver_events(app: &Arc<App>, event: &str, at: i64, data: &Value) {
    let Some(permission) = Permission::of_event(event) else { return };
    let holding = match app.plugins.holding(permission).await {
        Ok(holding) => holding,
        Err(error) => {
            tracing::error!(%error, "cannot read the plugins");
            return;
        }
    };
    for (id, _) in holding {
        let live = app.plugins.live(&id);
        let mut queue = lock(&live.events);
        let sender = queue.get_or_insert_with(|| {
            let (sender, jobs) = mpsc::channel(WAITING);
            tokio::spawn(deliver(Arc::downgrade(app), id.clone(), jobs));
            sender
        });
        // Each attempt is its own request; this names the event across them.
        let input = json!({ "id": new_id(), "event": event, "created_at": at, "data": data });
        if sender.try_send(Job { permission, input }).is_err() {
            tracing::warn!(plugin = %id, "too many events are waiting; one was dropped");
        }
    }
}

/// Empties one plugin's queue. Ends when the plugin is removed and its queue dropped.
async fn deliver(app: Weak<App>, id: String, mut jobs: mpsc::Receiver<Job>) {
    while let Some(job) = jobs.recv().await {
        let mut waits = RETRY_AFTER.iter();
        loop {
            let again = {
                let Some(app) = app.upgrade() else { return };
                if app.jobs.is_stopping() {
                    return;
                }
                // Checked each time: it may have been turned off or lost the permission.
                match app.plugins.prepare(&id, "event", Some(job.permission), job.input.clone()).await {
                    Ok(prepared) => {
                        match app
                            .plugins
                            .finish::<Reply>(&id, "event", prepared, MAX_ANSWER, CALL_WITHIN)
                            .await
                        {
                            Ok(reply) => {
                                if let Err(error) = act(&app, &id, reply).await {
                                    tracing::warn!(plugin = %id, %error, "cannot do what a plugin asked");
                                }
                                false
                            }
                            Err(error) => error.again,
                        }
                    }
                    Err(_) => false,
                }
            };
            match waits.next() {
                Some(wait) if again => tokio::time::sleep(*wait).await,
                _ => break,
            }
        }
    }
}

/// Does what a reply asks, as far as the plugin's permissions go. There is one thing that
/// can be asked: that a library be scanned.
async fn act(app: &App, id: &str, reply: Reply) -> Result<RunReport> {
    let mut report = RunReport::default();
    if reply.actions.is_empty() {
        return Ok(report);
    }
    // Read now: the permission may have gone while the plugin was answering.
    let allowed =
        app.plugins.holding(Permission::LibrariesScan).await?.into_iter().find(|(other, _)| other == id);
    let Some((_, manifest)) = allowed else {
        report.refused.push("It may not ask for anything to be done.".into());
        return Ok(report);
    };
    if reply.actions.len() > MAX_ACTIONS {
        report.refused.push("Only the first 20 things asked for were looked at.".into());
    }
    for action in reply.actions.iter().take(MAX_ACTIONS) {
        if action.get("type").and_then(Value::as_str) != Some("scan_library") {
            report.refused.push("Something this server does not do was asked for.".into());
            continue;
        }
        let library = action.get("library_id").and_then(Value::as_str).unwrap_or_default();
        let name: Option<String> = db::query_scalar("SELECT name FROM libraries WHERE id = ?")
            .bind(library)
            .fetch_optional(&app.db.read)
            .await?;
        let Some(name) = name else {
            report.refused.push("A library that does not exist was named.".into());
            continue;
        };
        {
            let mut scanned = lock(&app.plugins.scanned);
            let key = (id.to_owned(), library.to_owned());
            if scanned.get(&key).is_some_and(|at| at.elapsed() < SCAN_AGAIN_AFTER) {
                report.refused.push(format!("{name} was scanned for it less than ten minutes ago."));
                continue;
            }
            scanned.insert(key, Instant::now());
        }
        app.jobs.enqueue_scan(library, false, false, None).await?;
        let actor = format!("plugin {}", manifest.name);
        audit::record(&app.db, Some((id, &actor)), "plugin.scan_requested", Some(library), None).await;
        report.scanned.push(name);
    }
    Ok(report)
}

/// Runs an automation once, now.
pub async fn run(app: &App, id: &str) -> Result<RunReport> {
    let plugin = app.plugins.get(id).await?;
    if !plugin.kinds.contains(&Kind::Automation) {
        return Err(AppError::invalid("not_automation", "That plugin has nothing to run."));
    }
    let mut input = json!({});
    let row = app.plugins.row(id).await?;
    if row.permissions(&row.manifest()?).contains(&Permission::LibrariesRead) {
        let libraries: Vec<(String, String)> =
            db::query_as("SELECT id, name FROM libraries ORDER BY name").fetch_all(&app.db.read).await?;
        let libraries: Vec<Value> =
            libraries.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
        input = json!({ "libraries": libraries });
    }
    let reply: Reply =
        app.plugins.call_for_admin(id, "schedule.run", Permission::LibrariesScan, input).await?;
    db::query("UPDATE plugins SET last_run_at = ? WHERE id = ?")
        .bind(now_ms())
        .bind(id)
        .execute(&app.db.write)
        .await?;
    act(app, id, reply).await
}

/// Automations whose time has come. Marked as run first, so that one that fails waits its
/// turn like any other.
async fn due(plugins: &Plugins, now: i64) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for (id, manifest) in plugins.holding(Permission::LibrariesScan).await? {
        let Some(every) = manifest.every_minutes else { continue };
        let marked = db::query(
            "UPDATE plugins SET last_run_at = ?1 WHERE id = ?2 AND COALESCE(last_run_at, created_at) <= ?3",
        )
        .bind(now)
        .bind(&id)
        .bind(now - i64::from(every) * 60_000)
        .execute(&plugins.db.write)
        .await?;
        if marked.rows_affected() == 1 {
            found.push(id);
        }
    }
    Ok(found)
}

/// Runs automations on their schedules until shutdown.
pub async fn schedule(weak: Weak<App>) {
    loop {
        tokio::time::sleep(TICK).await;
        let Some(app) = weak.upgrade() else { return };
        if app.jobs.is_stopping() {
            return;
        }
        match due(&app.plugins, now_ms()).await {
            Ok(ids) => {
                for id in ids {
                    let app = app.clone();
                    tokio::spawn(async move {
                        if let Err(error) = run(&app, &id).await {
                            tracing::warn!(plugin = %id, %error, "a scheduled run failed");
                        }
                    });
                }
            }
            Err(error) => tracing::error!(%error, "cannot look for automations to run"),
        }
    }
}

#[cfg(test)]
mod tests {
    use shelfphonic_storage::Outbound;

    use super::*;
    use crate::db::Db;
    use crate::secrets::Secrets;

    #[tokio::test]
    async fn an_automation_is_due_once_each_interval_and_only_while_on() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = Plugins {
            db: Db::open(&dir.path().join("db")).await.unwrap(),
            secrets: Secrets::new(&dir.path().join("secrets.key")).unwrap(),
            outbound: Outbound::default(),
            live: Default::default(),
            scanned: Default::default(),
        };
        let manifest = json!({
            "manifest": 1, "id": "org.example.a", "name": "A", "version": "1", "protocols": [1],
            "kinds": ["automation"], "permissions": ["libraries.scan"], "every_minutes": 15
        });
        db::query(
            "INSERT INTO plugins (id, plugin_key, address, manifest, approved, enabled, created_at)
             VALUES ('p', 'org.example.a', x'00', ?, '[\"libraries.scan\"]', 1, 0)",
        )
        .bind(manifest.to_string())
        .execute(&plugins.db.write)
        .await
        .unwrap();
        let quarter = 15 * 60_000;
        assert!(due(&plugins, quarter - 1).await.unwrap().is_empty());
        assert_eq!(due(&plugins, quarter).await.unwrap(), ["p"]);
        assert!(due(&plugins, quarter + 1).await.unwrap().is_empty());
        assert_eq!(due(&plugins, 2 * quarter).await.unwrap(), ["p"]);
        db::query("UPDATE plugins SET enabled = FALSE").execute(&plugins.db.write).await.unwrap();
        assert!(due(&plugins, 10 * quarter).await.unwrap().is_empty());
    }

    #[test]
    fn a_reply_may_say_nothing() {
        assert!(serde_json::from_str::<Reply>("{}").unwrap().actions.is_empty());
    }
}
