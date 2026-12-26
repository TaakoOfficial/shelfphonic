//! One book at a time, behind everyone who is looking something up themselves. Each step is
//! safe to do again, so a restart in the middle of one repeats it.

use crate::db;
use std::sync::{Arc, Weak};
use std::time::Duration;

use shelfphonic_media::cover;

use super::{Proposal, apply, confidence, gaps};
use crate::App;
use crate::auth::Viewer;
use crate::catalog::{self, WorkDetail, edit};
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::metadata::{Match, Pace, Source};
use crate::plugins::{self, PluginMatch, Unanswered};
use crate::ratings;

/// Rest between books, so that a run asks less often than the once a second allowed.
const REST: Duration = Duration::from_secs(2);
/// How long to leave a source alone after it says to slow down.
const LIMITED: i64 = 15 * 60_000;
/// Times one book is tried while its source can't be reached.
const TRIES: i64 = 5;
/// How long to wait for a plugin that is off or waits for approval before looking again.
const NOT_READY: i64 = 60_000;

struct Next {
    run: String,
    user: String,
    work: String,
    apply_confident: bool,
    /// A built-in source's id, or a metadata plugin's.
    source: String,
    /// A cover to fetch, and whether it may replace one.
    cover: Option<(i64, bool)>,
    /// How a plugin names that cover.
    cover_ref: Option<String>,
}

/// A run that may be served now. A built-in source must be turned on and not have asked for
/// a rest; a plugin says for itself, when it is asked, whether it is ready. The names are
/// those of [`Source::ALL`].
const READY: &str = "r.not_before <= ?
     AND (r.source NOT IN ('openlibrary', 'dnb', 'loc')
          OR r.source IN (SELECT id FROM metadata_providers WHERE enabled))
     AND NOT EXISTS (SELECT 1 FROM match_pause p WHERE p.source = r.source AND p.until > ?)";

/// An accepted cover comes before the next lookup.
async fn next(app: &App) -> Result<Option<Next>> {
    let now = now_ms();
    type Cover = (String, String, String, i64, bool, Option<String>, String);
    let cover: Option<Cover> = db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT r.id, r.user_id, i.work_id, i.cover_id, i.cover_replace, i.cover_ref, r.source
         FROM match_items i JOIN match_runs r ON r.id = i.run_id
         WHERE i.cover_id IS NOT NULL AND {READY}
         ORDER BY r.served_at, r.created_at, i.position LIMIT 1"
    )))
    .bind(now)
    .bind(now)
    .fetch_optional(&app.db.read)
    .await?;
    if let Some((run, user, work, id, replace, cover_ref, source)) = cover {
        let cover = Some((id, replace));
        return Ok(Some(Next { run, user, work, apply_confident: false, source, cover, cover_ref }));
    }
    let item: Option<(String, String, String, bool, String)> = db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT r.id, r.user_id, i.work_id, r.apply_confident, r.source
         FROM match_runs r JOIN match_items i ON i.run_id = r.id
         WHERE r.state = 'looking' AND i.state = 'waiting' AND {READY}
         ORDER BY r.served_at, r.created_at, i.position LIMIT 1"
    )))
    .bind(now)
    .bind(now)
    .fetch_optional(&app.db.read)
    .await?;
    Ok(item.map(|(run, user, work, apply_confident, source)| Next {
        run,
        user,
        work,
        apply_confident,
        source,
        cover: None,
        cover_ref: None,
    }))
}

/// Runs whose books are all dealt with, or were deleted, are done. Ones whose owner may no
/// longer edit are stopped at once, even while they wait out a limit.
async fn settle(app: &App) -> Result<()> {
    db::query(
        "UPDATE match_runs SET state = 'cancelled', note = NULL WHERE state = 'looking' AND user_id IN
           (SELECT id FROM users WHERE id NOT IN (SELECT id FROM usable_accounts)
              OR (NOT can_edit AND role <> 'admin'))",
    )
    .execute(&app.db.write)
    .await?;
    db::query(
        "UPDATE match_runs SET state = 'done', note = NULL WHERE state = 'looking' AND NOT EXISTS
           (SELECT 1 FROM match_items i WHERE i.run_id = match_runs.id AND i.state = 'waiting')",
    )
    .execute(&app.db.write)
    .await?;
    Ok(())
}

async fn finish(app: &App, next: &Next, state: &str, note: Option<&str>) -> Result<()> {
    db::query(
        "UPDATE match_items SET state = ?, note = ? WHERE run_id = ? AND work_id = ? AND state = 'waiting'",
    )
    .bind(state)
    .bind(note)
    .bind(&next.run)
    .bind(&next.work)
    .execute(&app.db.write)
    .await?;
    Ok(())
}

async fn drop_cover(app: &App, next: &Next, note: Option<&str>) -> Result<()> {
    db::query("UPDATE match_items SET cover_id = NULL, note = ? WHERE run_id = ? AND work_id = ?")
        .bind(note)
        .bind(&next.run)
        .bind(&next.work)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// The source answered, so nothing needs to wait.
async fn answered(app: &App, run: &str) -> Result<()> {
    db::query("UPDATE match_runs SET note = NULL, attempts = 0, not_before = 0 WHERE id = ?")
        .bind(run)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// Waits before asking again, or gives up on this book.
async fn hold(app: &App, next: &Next, error: &AppError) -> Result<()> {
    let attempts: i64 = db::query_scalar("SELECT attempts FROM match_runs WHERE id = ?")
        .bind(&next.run)
        .fetch_optional(&app.db.read)
        .await?
        .unwrap_or_default();
    let limited = error.code() == "lookup_limited";
    let unreachable = error.code() == "lookup_unreachable";
    // A book whose own request fails every time must not hold up the rest.
    if unreachable && attempts + 1 >= TRIES {
        answered(app, &next.run).await?;
        return match next.cover {
            Some(_) => drop_cover(app, next, Some("The cover couldn't be fetched.")).await,
            None => finish(app, next, "failed", Some(&error.to_string())).await,
        };
    }
    let wait = if limited {
        LIMITED
    } else if error.code() == "source_not_ready" {
        NOT_READY
    } else {
        (15_000_i64 << attempts.min(6)).min(LIMITED)
    };
    if limited {
        db::query(
            "INSERT INTO match_pause (source, until) VALUES (?, ?)
             ON CONFLICT (source) DO UPDATE SET until = excluded.until",
        )
        .bind(&next.source)
        .bind(now_ms() + wait)
        .execute(&app.db.write)
        .await?;
    }
    db::query("UPDATE match_runs SET note = ?, attempts = ?, not_before = ? WHERE id = ?")
        .bind(error.to_string())
        .bind(if unreachable { attempts + 1 } else { attempts })
        .bind(now_ms() + wait)
        .bind(&next.run)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

fn passing(error: &AppError) -> bool {
    matches!(error.code(), "lookup_limited" | "lookup_unreachable" | "lookup_busy" | "source_not_ready")
}

async fn cover_bytes(app: &App, next: &Next, id: u64) -> Result<Vec<u8>> {
    let Some(cover_ref) = &next.cover_ref else {
        return app.lookup.cover(id, true, Pace::Batch).await;
    };
    plugins::metadata_cover(&app.plugins, &next.source, cover_ref).await.map_err(|error| match error.code() {
        "plugin_off" => AppError::conflict("source_not_ready", error.to_string()),
        _ => error,
    })
}

async fn fetch_cover(app: &App, viewer: &Viewer, next: &Next, id: u64, replace: bool) -> Result<()> {
    let bytes = cover_bytes(app, next, id).await?;
    let dir = app.config.covers_dir();
    let stored =
        tokio::task::spawn_blocking(move || cover::store(&dir, &bytes)).await.map_err(AppError::internal)?;
    let Ok(stored) = stored else {
        return drop_cover(app, next, Some("The cover isn't a picture that can be used.")).await;
    };
    let _applying = app.matching.applying.lock().await;
    let still: bool = db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM match_items WHERE run_id = ? AND work_id = ? AND cover_id IS NOT NULL)",
    )
    .bind(&next.run)
    .bind(&next.work)
    .fetch_one(&app.db.write)
    .await?;
    if still {
        edit::fill_cover(&app.db, viewer, &next.work, &stored, !replace).await?;
        drop_cover(app, next, None).await?;
    }
    Ok(())
}

fn known<'a>(work: &'a WorkDetail, authors: &'a [String]) -> confidence::Known<'a> {
    confidence::Known {
        title: &work.summary.title,
        subtitle: work.summary.subtitle.as_deref(),
        authors,
        published_year: work.summary.published_year,
    }
}

/// What a source found: the matches, and for each, how a plugin names it if it has a cover
/// and the description it sent along.
struct Found {
    matches: Vec<Match>,
    cover_refs: Vec<Option<String>>,
    descriptions: Vec<Option<String>>,
}

fn from_plugin(found: Vec<PluginMatch>) -> Found {
    let cover_refs = found.iter().map(|m| m.has_cover.then(|| m.id.clone())).collect();
    let descriptions = found.iter().map(|m| m.description.clone()).collect();
    let matches = found
        .into_iter()
        .map(|m| Match {
            // Not read for a plugin's: the run says where it came from.
            source: Source::default(),
            id: m.id,
            title: m.title,
            subtitle: m.subtitle,
            authors: m.authors,
            published_year: m.published_year,
            genres: m.genres,
            cover_id: None,
            description: None,
            age_rating: None,
            age_statement: None,
        })
        .collect();
    Found { matches, cover_refs, descriptions }
}

async fn ask(app: &App, next: &Next, title: &str, author: Option<&str>) -> Result<Found> {
    if let Some(source) = Source::from_id(&next.source) {
        let matches = app.lookup.search(source, title, author, Pace::Batch).await?;
        let none = vec![None; matches.len()];
        return Ok(Found { matches, cover_refs: none.clone(), descriptions: none });
    }
    match plugins::metadata_search_many(&app.plugins, &next.source, title, author).await {
        Ok(found) => Ok(from_plugin(found)),
        Err(Unanswered::NotReady(why)) => Err(AppError::conflict("source_not_ready", why)),
        Err(Unanswered::Later(why)) => Err(AppError::upstream("lookup_unreachable", why)),
        Err(Unanswered::Gone) => {
            Err(AppError::conflict("source_gone", "The plugin that was asked has been removed."))
        }
        Err(Unanswered::Book(why)) => Err(AppError::upstream("plugin_failed", why)),
    }
}

async fn look_up(app: &App, viewer: &Viewer, next: &Next) -> Result<()> {
    let work = catalog::get_work(&app.db.read, viewer, &next.work).await?;
    let authors: Vec<String> = work.summary.authors.iter().map(|a| a.name.clone()).collect();
    let cut = |text: &str, most: usize| text.chars().take(most).collect::<String>();
    let title = cut(&work.summary.title, 300);
    let author = authors.first().map(|a| cut(a, 200));
    let source = Source::from_id(&next.source);
    let name = source.map_or("The plugin", Source::name);
    let Found { matches, mut cover_refs, mut descriptions } =
        ask(app, next, &title, author.as_deref()).await?;
    // Only what a built-in record states is kept as an age suggestion.
    if let Some(source) = source {
        ratings::suggest(&app.db, &next.work, source, &known(&work, &authors), &matches).await?;
    }

    let Some(best) = confidence::best(&known(&work, &authors), &matches) else {
        let note = format!("{name} found nothing with this title and author.");
        return finish(app, next, "unmatched", Some(&note)).await;
    };
    let found = matches[best].clone();
    // Asked for only when the book has none, to ask as little as possible.
    let wanted = work.description.is_none() && !work.locked_fields.iter().any(|f| f == "description");
    let description = if source.is_none() {
        // A plugin sends it with the match.
        descriptions.swap_remove(best).filter(|_| wanted)
    } else if wanted && source == Some(Source::Openlibrary) {
        match app.lookup.description(&found.id, Pace::Batch).await {
            Ok(description) => description,
            Err(error) if passing(&error) => return Err(error),
            Err(_) => None,
        }
    } else {
        // A library catalogue gives it with the search.
        found.description.clone().filter(|_| wanted)
    };
    let cover_ref = cover_refs.swap_remove(best);
    let proposal = Proposal { found, description, cover_ref };

    let _applying = app.matching.applying.lock().await;
    // Stopped or discarded while the answer was on its way.
    let still: bool = db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM match_runs r JOIN match_items i ON i.run_id = r.id
         WHERE r.id = ? AND r.state = 'looking' AND i.work_id = ? AND i.state = 'waiting')",
    )
    .bind(&next.run)
    .bind(&next.work)
    .fetch_one(&app.db.write)
    .await?;
    if !still {
        return Ok(());
    }
    // As the book is now, in case somebody edited it during the lookup.
    let work = catalog::get_work(&app.db.read, viewer, &next.work).await?;
    if super::changes(&work, &proposal).iter().all(|c| c.edited) {
        let note = format!("{name} has nothing to add.");
        return finish(app, next, "unmatched", Some(&note)).await;
    }
    let authors: Vec<String> = work.summary.authors.iter().map(|a| a.name.clone()).collect();
    // A plugin decides what it returns, so could meet the rule by copying the question: its
    // matches are never called certain.
    let confident = source.is_some() && confidence::certain(&known(&work, &authors), &matches) == Some(best);
    db::query("UPDATE match_items SET proposal = ?, confident = ? WHERE run_id = ? AND work_id = ?")
        .bind(serde_json::to_string(&proposal).map_err(AppError::internal)?)
        .bind(confident)
        .bind(&next.run)
        .bind(&next.work)
        .execute(&app.db.write)
        .await?;
    let fields = gaps(&work, &proposal, &next.source);
    if next.apply_confident && confident && !fields.is_empty() {
        apply(&app.db, viewer, &next.run, &next.work, &proposal, &fields, true).await
    } else {
        finish(app, next, "proposed", None).await
    }
}

/// Does one thing. False when there is nothing to do.
async fn step(app: &App) -> Result<bool> {
    if app.instance.suspended() {
        return Ok(false);
    }
    // While a source is off nothing is sent to it, and its runs wait.
    settle(app).await?;
    let Some(next) = next(app).await? else { return Ok(false) };
    db::query("UPDATE match_runs SET served_at = ? WHERE id = ?")
        .bind(now_ms())
        .bind(&next.run)
        .execute(&app.db.write)
        .await?;
    // Permissions as they are now: the person may have lost them since starting.
    let viewer = app.auth.viewer(&next.user).await?.filter(Viewer::can_edit);
    // A cover can still be queued after the run has stopped.
    let Some(viewer) = viewer else {
        db::query("UPDATE match_items SET cover_id = NULL WHERE run_id = ?")
            .bind(&next.run)
            .execute(&app.db.write)
            .await?;
        return Ok(true);
    };
    let outcome = match next.cover {
        Some((id, replace)) => {
            fetch_cover(app, &viewer, &next, u64::try_from(id).unwrap_or_default(), replace).await
        }
        None => look_up(app, &viewer, &next).await,
    };
    let mut tried = next.cover.is_none();
    match outcome {
        Ok(()) => answered(app, &next.run).await?,
        // Nothing more can be asked; what was found stays to be reviewed.
        Err(error) if error.code() == "source_gone" => {
            tried = false;
            db::query("UPDATE match_runs SET state = 'cancelled', note = ? WHERE id = ?")
                .bind(error.to_string())
                .bind(&next.run)
                .execute(&app.db.write)
                .await?;
            db::query("UPDATE match_items SET cover_id = NULL WHERE run_id = ?")
                .bind(&next.run)
                .execute(&app.db.write)
                .await?;
        }
        Err(error) if passing(&error) => {
            // Not looked up yet, so it keeps its place at the front of the next run.
            tried = false;
            hold(app, &next, &error).await?;
        }
        // This book's own trouble: record it and go on.
        Err(error) => {
            let message = error.to_string();
            match next.cover {
                Some(_) => drop_cover(app, &next, Some(&message)).await?,
                None => finish(app, &next, "failed", Some(&message)).await?,
            }
        }
    }
    if tried {
        db::query(
            "INSERT INTO match_tried (work_id, at) SELECT id, ? FROM works WHERE id = ?
             ON CONFLICT (work_id) DO UPDATE SET at = excluded.at",
        )
        .bind(now_ms())
        .bind(&next.work)
        .execute(&app.db.write)
        .await?;
    }
    settle(app).await?;
    Ok(true)
}

/// Works through runs until shutdown.
pub async fn work(app: Weak<App>) {
    loop {
        let Some(app): Option<Arc<App>> = app.upgrade() else { return };
        if app.jobs.is_stopping() {
            return;
        }
        let wait = match step(&app).await {
            Ok(true) => REST,
            Ok(false) => Duration::from_secs(5),
            Err(error) => {
                tracing::error!(%error, "cannot go on looking up books");
                Duration::from_secs(30)
            }
        };
        if wait == REST {
            tokio::time::sleep(wait).await;
        } else {
            tokio::select! {
                () = app.matching.wake.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }
}
