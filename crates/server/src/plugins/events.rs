//! Telling plugins what happened, running automations, and doing the few things they may ask
//! for in reply. What is waiting to be told is kept in the database, so that a restart loses
//! none of it.

use crate::db;
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::FromRow;
use tokio::sync::mpsc;
use utoipa::ToSchema;

use super::{CALL_WITHIN, Kind, MAX_ANSWER, Permission, Plugins};
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};
use crate::{App, audit, backups};

/// Events waiting for one plugin.
const WAITING: i64 = 100;
/// Waits before the second and third attempts.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
/// An event older than this is no longer news.
const GOOD_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// Things one reply may ask for.
const MAX_ACTIONS: usize = 20;
/// A plugin has one library scanned at most this often, so that a scan that tells it about a
/// scan can't go round for ever.
const SCAN_AGAIN_AFTER_MS: i64 = 10 * 60 * 1000;
const REFRESH_AGAIN_AFTER_MS: i64 = 60 * 60 * 1000;
const BACKUP_AGAIN_AFTER_MS: i64 = 24 * 60 * 60 * 1000;
const TICK: Duration = Duration::from_secs(30);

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
    /// Other things that were done.
    pub done: Vec<String>,
    /// What was asked for and not done, and why.
    pub refused: Vec<String>,
}

#[derive(FromRow)]
struct Waiting {
    id: String,
    permission: String,
    input: String,
    attempts: i64,
    created_at: i64,
}

impl Plugins {
    /// Writes down an event for every plugin that may be told of it. Never waits for a
    /// plugin, and must not be called while a write transaction is open.
    pub async fn keep_event(&self, event: &str, at: i64, data: &Value) -> Result<()> {
        let Some(permission) = Permission::of_event(event) else { return Ok(()) };
        let name = serde_json::to_value(permission).map_err(AppError::internal)?;
        let name = name.as_str().unwrap_or_default().to_owned();
        for (id, _, _) in self.holding_where(|granted| granted.contains(&permission)).await? {
            // Each attempt is its own request; this names the event across them.
            let input = json!({ "id": new_id(), "event": event, "created_at": at, "data": data });
            let added = db::query(
                "INSERT INTO plugin_deliveries (id, plugin_id, permission, input, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5
                 WHERE (SELECT COUNT(*) FROM plugin_deliveries WHERE plugin_id = ?2) < ?6",
            )
            .bind(new_id())
            .bind(&id)
            .bind(&name)
            .bind(input.to_string())
            .bind(at)
            .bind(WAITING)
            .execute(&self.db.write)
            .await?;
            if added.rows_affected() == 0 {
                tracing::warn!(plugin = %id, "too many events are waiting; one was dropped");
            }
        }
        self.wake.notify_one();
        Ok(())
    }
}

/// What to do after looking at a plugin's queue.
enum Next {
    Again,
    After(Duration),
    Empty,
    Stop,
}

async fn discard(app: &App, delivery: &str) -> Result<()> {
    db::query("DELETE FROM plugin_deliveries WHERE id = ?").bind(delivery).execute(&app.db.write).await?;
    Ok(())
}

/// One attempt at the oldest event of one plugin.
async fn step(app: &Arc<App>, id: &str) -> Result<Next> {
    if app.jobs.is_stopping() {
        return Ok(Next::Stop);
    }
    let waiting: Option<Waiting> = db::query_as(
        "SELECT id, permission, input, attempts, created_at FROM plugin_deliveries
         WHERE plugin_id = ? ORDER BY created_at, id LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&app.db.read)
    .await?;
    let Some(waiting) = waiting else { return Ok(Next::Empty) };
    let permission = serde_json::from_value::<Permission>(Value::String(waiting.permission.clone()));
    let input = serde_json::from_str::<Value>(&waiting.input);
    // All its attempts may have been used by runs that ended without saying how they went.
    let spent = waiting.attempts > RETRY_AFTER.len() as i64 || now_ms() - waiting.created_at > GOOD_FOR_MS;
    let (Ok(permission), Ok(input), false) = (permission, input, spent) else {
        discard(app, &waiting.id).await?;
        return Ok(Next::Again);
    };
    // Checked each time: it may have been turned off or lost the permission.
    let prepared = match app.plugins.prepare(id, "event", Some(permission), input).await {
        Ok(prepared) => prepared,
        Err(error) if matches!(error.code(), "plugin_off" | "plugin_not_found" | "plugin_unreadable") => {
            discard(app, &waiting.id).await?;
            return Ok(Next::Again);
        }
        Err(error) => return Err(error),
    };
    // Held until the outcome is written down, which a shutdown waits for.
    let _sending = app.sending.clone().read_owned().await;
    let number = waiting.attempts + 1;
    // Counted before it is made, so that one that brings the server down is not tried for ever.
    db::query("UPDATE plugin_deliveries SET attempts = ? WHERE id = ?")
        .bind(number)
        .bind(&waiting.id)
        .execute(&app.db.write)
        .await?;
    match app.plugins.finish::<Reply>(id, "event", prepared, MAX_ANSWER, CALL_WITHIN).await {
        Ok(reply) => {
            if let Err(error) = act(app, id, reply).await {
                tracing::warn!(plugin = %id, %error, "cannot do what a plugin asked");
            }
            discard(app, &waiting.id).await?;
            Ok(Next::Again)
        }
        Err(error) => {
            let wait = usize::try_from(number - 1).ok().and_then(|n| RETRY_AFTER.get(n));
            match wait.filter(|_| error.again) {
                Some(wait) => Ok(Next::After(*wait)),
                None => {
                    discard(app, &waiting.id).await?;
                    Ok(Next::Again)
                }
            }
        }
    }
}

/// Empties one plugin's queue each time it is told there is something in it.
async fn deliver(app: Weak<App>, id: String, mut signals: mpsc::Receiver<()>) {
    while signals.recv().await.is_some() {
        loop {
            let next = {
                let Some(app) = app.upgrade() else { return };
                step(&app, &id).await
            };
            match next {
                Ok(Next::Again) => {}
                Ok(Next::After(wait)) => tokio::time::sleep(wait).await,
                Ok(Next::Empty) => break,
                Ok(Next::Stop) => return,
                Err(error) => {
                    tracing::warn!(plugin = %id, %error, "cannot tell a plugin of an event");
                    break;
                }
            }
        }
    }
}

/// Starts a task for each plugin that has something waiting, beginning with what an earlier
/// run left.
pub async fn work(app: Weak<App>) {
    let Some(wake) = app.upgrade().map(|app| app.plugins.wake.clone()) else { return };
    let mut queues: HashMap<String, mpsc::Sender<()>> = HashMap::new();
    loop {
        let found = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            let all: sqlx::Result<Vec<String>> =
                db::query_scalar("SELECT id FROM plugins").fetch_all(&app.db.read).await;
            let waiting: sqlx::Result<Vec<String>> =
                db::query_scalar("SELECT DISTINCT plugin_id FROM plugin_deliveries")
                    .fetch_all(&app.db.read)
                    .await;
            all.and_then(|all| Ok((all, waiting?)))
        };
        match found {
            Ok((all, waiting)) => {
                // Only for one that is gone: two tasks for one plugin would send things twice.
                queues.retain(|id, _| all.contains(id));
                for id in waiting {
                    let queue = queues.entry(id.clone()).or_insert_with(|| {
                        let (sender, signals) = mpsc::channel(1);
                        tokio::spawn(deliver(app.clone(), id.clone(), signals));
                        sender
                    });
                    // Full means that it has not yet looked since it was last told.
                    let _ = queue.try_send(());
                }
            }
            Err(error) => tracing::error!(%error, "cannot read the plugins' events"),
        }
        // Also looked at now and then, in case a queue was left by a failing database.
        tokio::select! {
            () = wake.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

/// Takes the plugin's turn at something it may ask for only so often. False if it had one
/// too recently. Kept in the database, so that a restart does not give it another.
async fn claim(app: &App, id: &str, action: &str, target: &str, every_ms: i64) -> Result<bool> {
    let now = now_ms();
    let claimed = db::query(
        "INSERT INTO plugin_actions (plugin_id, action, target, at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (plugin_id, action, target) DO UPDATE SET at = excluded.at
         WHERE plugin_actions.at <= ?5",
    )
    .bind(id)
    .bind(action)
    .bind(target)
    .bind(now)
    .bind(now - every_ms)
    .execute(&app.db.write)
    .await?;
    Ok(claimed.rows_affected() == 1)
}

async fn scan_library(app: &App, id: &str, action: &Value, report: &mut RunReport) -> Result<Option<String>> {
    let library = action.get("library_id").and_then(Value::as_str).unwrap_or_default();
    let name: Option<String> = db::query_scalar("SELECT name FROM libraries WHERE id = ?")
        .bind(library)
        .fetch_optional(&app.db.read)
        .await?;
    let Some(name) = name else {
        report.refused.push("A library that does not exist was named.".into());
        return Ok(None);
    };
    if !claim(app, id, "scan_library", library, SCAN_AGAIN_AFTER_MS).await? {
        report.refused.push(format!("{name} was scanned for it less than ten minutes ago."));
        return Ok(None);
    }
    app.jobs.enqueue_scan(library, false, false, None).await?;
    report.scanned.push(name);
    Ok(Some(library.to_owned()))
}

/// Puts every podcast feed at the head of the queue that reads them one at a time.
async fn refresh_podcasts(app: &App, id: &str, report: &mut RunReport) -> Result<bool> {
    let shows: i64 = db::query_scalar("SELECT COUNT(*) FROM podcasts").fetch_one(&app.db.read).await?;
    if shows == 0 {
        report.refused.push("There are no podcasts.".into());
        return Ok(false);
    }
    if !claim(app, id, "refresh_podcasts", "", REFRESH_AGAIN_AFTER_MS).await? {
        report.refused.push("The podcasts were read for it less than an hour ago.".into());
        return Ok(false);
    }
    db::query("UPDATE podcasts SET checked_at = NULL").execute(&app.db.write).await?;
    app.podcasts.feeds_waiting.notify_one();
    report.done.push("The podcast feeds are being read again.".into());
    Ok(true)
}

async fn create_backup(app: &App, id: &str, report: &mut RunReport) -> Result<bool> {
    if !claim(app, id, "create_backup", "", BACKUP_AGAIN_AFTER_MS).await? {
        report.refused.push("A backup was taken for it less than a day ago.".into());
        return Ok(false);
    }
    if let Err(error) = backups::take_for_plugin(app).await {
        tracing::warn!(plugin = %id, error = %format_args!("{error:#}"), "a plugin's backup failed");
        // Nothing was made, so it may ask again.
        db::query("DELETE FROM plugin_actions WHERE plugin_id = ? AND action = 'create_backup'")
            .bind(id)
            .execute(&app.db.write)
            .await?;
        report.refused.push("The backup failed. The server's log says why.".into());
        return Ok(false);
    }
    report.done.push("A backup of the database was taken.".into());
    Ok(true)
}

/// Does what a reply asks, as far as the plugin's permissions go.
async fn act(app: &App, id: &str, reply: Reply) -> Result<RunReport> {
    let mut report = RunReport::default();
    if reply.actions.is_empty() {
        return Ok(report);
    }
    // Read now: a permission may have gone while the plugin was answering.
    let allowed = app.plugins.holding_where(|_| true).await?.into_iter().find(|(other, _, _)| other == id);
    let Some((_, manifest, granted)) = allowed else {
        report.refused.push("It may not ask for anything to be done.".into());
        return Ok(report);
    };
    if reply.actions.len() > MAX_ACTIONS {
        report.refused.push("Only the first 20 things asked for were looked at.".into());
    }
    let actor = format!("plugin {}", manifest.name);
    for action in reply.actions.iter().take(MAX_ACTIONS) {
        let kind = action.get("type").and_then(Value::as_str);
        let need = match kind {
            Some("scan_library") => Permission::LibrariesScan,
            Some("refresh_podcasts") => Permission::PodcastsRefresh,
            Some("create_backup") => Permission::BackupsCreate,
            _ => {
                report.refused.push("Something this server does not do was asked for.".into());
                continue;
            }
        };
        if !granted.contains(&need) {
            report.refused.push("Something it was not approved to ask for was asked.".into());
            continue;
        }
        let audited = match need {
            Permission::LibrariesScan => scan_library(app, id, action, &mut report)
                .await?
                .map(|library| ("plugin.scan_requested", Some(library))),
            Permission::PodcastsRefresh => {
                refresh_podcasts(app, id, &mut report).await?.then_some(("plugin.podcasts_refreshed", None))
            }
            _ => create_backup(app, id, &mut report).await?.then_some(("plugin.backup_created", None)),
        };
        if let Some((what, target)) = audited {
            audit::record(&app.db, Some((id, &actor)), what, target.as_deref(), None).await;
        }
    }
    Ok(report)
}

/// Runs an automation once, now.
pub async fn run(app: &App, id: &str) -> Result<RunReport> {
    let plugin = app.plugins.get(id).await?;
    if !plugin.kinds.contains(&Kind::Automation) {
        return Err(AppError::invalid("not_automation", "That plugin has nothing to run."));
    }
    let row = app.plugins.row(id).await?;
    let granted = row.permissions(&row.manifest()?);
    let mut input = json!({});
    if granted.contains(&Permission::LibrariesRead) {
        let libraries: Vec<(String, String)> =
            db::query_as("SELECT id, name FROM libraries ORDER BY name").fetch_all(&app.db.read).await?;
        let libraries: Vec<Value> =
            libraries.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
        input = json!({ "libraries": libraries });
    }
    // Running takes something it may ask for; with nothing granted it is not ready.
    let need = granted.into_iter().find(|p| p.is_action()).unwrap_or(Permission::LibrariesScan);
    let reply: Reply = app.plugins.call_for_admin(id, "schedule.run", need, input).await?;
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
    let automations = plugins.holding_where(|granted| granted.iter().any(|p| p.is_action())).await?;
    for (id, manifest, _) in automations {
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
            wake: Default::default(),
        };
        let manifest = json!({
            "manifest": 1, "id": "org.example.a", "name": "A", "version": "1", "protocols": [1],
            "kinds": ["automation"], "permissions": ["backups.create"], "every_minutes": 15
        });
        db::query(
            "INSERT INTO plugins (id, plugin_key, address, manifest, approved, enabled, created_at)
             VALUES ('p', 'org.example.a', x'00', ?, '[\"backups.create\"]', TRUE, 0)",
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
