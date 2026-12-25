//! Brings accounts, listening positions, bookmarks and history over from an Audiobookshelf
//! backup. See docs/decisions/0008-import.md.

mod matching;
mod source;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqliteConnection;
use tokio::io::AsyncWriteExt;
use utoipa::ToSchema;

use crate::App;
use crate::audit;
use crate::auth::extract::ClientInfo;
use crate::auth::{self, Role, Viewer, check_username};
use crate::bookmarks;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};
use crate::listening::{self, Offline};
use crate::lists;
use crate::progress::{self, Brought, Past};
use matching::{Found, Matches};
use source::{Backup, Item};

/// Covers make backups large; the database inside is what counts.
const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// An uploaded backup that nobody imports is thrown away after this long.
const KEEP: Duration = Duration::from_secs(60 * 60);
/// How many books a report names. It always counts all of them.
const MAX_NAMED: usize = 300;

/// What to do with one of the backup's accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Make a new account.
    Create,
    /// Add to an account that is already here.
    Link,
    Skip,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonChoice {
    source_id: String,
    action: Action,
    /// The account to add to. Required with `link`.
    user_id: Option<String>,
}

/// People left out are matched by username, or get a new account.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportChoices {
    #[serde(default)]
    people: Vec<PersonChoice>,
}

/// What an import did, or what it would do.
#[derive(Debug, Serialize, ToSchema)]
pub struct ImportReport {
    id: String,
    /// False for a trial run, which changes nothing.
    applied: bool,
    source_version: Option<String>,
    people: Vec<PersonReport>,
    folders: Vec<FolderReport>,
    /// Books with something to bring over that were found here.
    books_found: usize,
    /// Collections made or added to.
    collections: usize,
    /// Books with something to bring over that were not, or not fully.
    books_with_problems: usize,
    /// The first 300 of those.
    problems: Vec<BookProblem>,
    left_out: LeftOut,
}

#[derive(Debug, Serialize, ToSchema)]
struct PersonReport {
    source_id: String,
    username: String,
    action: Action,
    /// The account that receives everything. Missing for one that a trial run would make.
    user_id: Option<String>,
    role: Role,
    notes: Vec<PersonNote>,
    /// Libraries a new account may see. Missing when it sees all of them.
    libraries: Option<Vec<String>>,
    positions_saved: usize,
    /// Brought over by an earlier import.
    positions_already_here: usize,
    /// Left alone, because this person was somewhere else in the book more recently here.
    positions_newer_here: usize,
    bookmarks: u64,
    listening_sessions: u64,
    /// Playlists made or added to.
    playlists: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum PersonNote {
    /// Another account has this name, so nothing was made for this person.
    UsernameTaken,
    /// This server doesn't allow the username, so nothing was made for this person.
    InvalidUsername,
    /// The backup has no password that works here. An administrator has to set one.
    NeedsPassword,
    /// They were kept from some books in a way this server can't do yet, so the new account
    /// starts turned off.
    LimitedContent,
    /// Their account was turned off, and stays off.
    TurnedOff,
}

#[derive(Debug, Serialize, ToSchema)]
struct FolderReport {
    /// As the other server knew it.
    path: String,
    library: String,
    books: usize,
    /// Where its books are here, most books first.
    found_in: Vec<FolderMatch>,
}

#[derive(Debug, Serialize, ToSchema)]
struct FolderMatch {
    library: String,
    path: String,
    books: usize,
}

#[derive(Debug, Serialize, ToSchema)]
struct BookProblem {
    title: String,
    path: String,
    reason: ProblemReason,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum ProblemReason {
    NotFound,
    /// More than one book here fits, and nothing tells which.
    Several,
    /// The recording here has another length. Finished books and history are brought over;
    /// places in the recording would be wrong.
    DifferentLength,
}

/// Things in the backup that this server can't hold yet.
#[derive(Debug, Default, Serialize, ToSchema)]
struct LeftOut {
    ebook_positions: usize,
    podcast_positions: usize,
    /// Positions in books the other server had already forgotten.
    deleted_books: usize,
    /// None of their books are here, or their owner is skipped.
    collections: usize,
    playlists: usize,
}

fn staged(app: &App, id: &str) -> Result<PathBuf> {
    let gone = || AppError::not_found("import_not_found", "That backup is no longer here. Choose it again.");
    let id = uuid::Uuid::try_parse(id).map_err(|_| gone())?;
    let path = app.config.imports_dir().join(format!("{id}.sqlite"));
    if path.is_file() { Ok(path) } else { Err(gone()) }
}

/// Removes every uploaded backup. They hold password hashes.
pub fn clear(imports: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(imports) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Takes a backup file and keeps only the database in it. Returns the new import's id.
pub async fn receive(app: &App, body: Body) -> Result<String> {
    let dir = app.config.imports_dir();
    tokio::fs::create_dir_all(&dir).await?;
    // The upload is kept only until it is used, and still has to fit while it is.
    let room = crate::instance::usage::room(app).await?;
    if room == Some(0) {
        return Err(AppError::storage_limit());
    }
    // Both files delete themselves if anything goes wrong or the client goes away.
    let archive = tempfile::NamedTempFile::new_in(&dir)?;
    let mut writer = tokio::fs::File::from_std(archive.reopen()?);
    let (mut stream, mut size) = (body.into_data_stream(), 0u64);
    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|_| AppError::invalid("upload_failed", "The upload was interrupted. Try again."))?
    {
        size += chunk.len() as u64;
        if size > MAX_BYTES {
            return Err(AppError::invalid("too_large", "That file is over 4 GB."));
        }
        if room.is_some_and(|room| size > room) {
            return Err(AppError::storage_limit());
        }
        writer.write_all(&chunk).await?;
    }
    writer.flush().await?;
    drop(writer);

    let id = new_id();
    let target = dir.join(format!("{id}.sqlite"));
    let kept = target.clone();
    tokio::task::spawn_blocking(move || {
        let mut database = tempfile::NamedTempFile::new_in(&dir)?;
        source::extract(archive.as_file(), database.as_file_mut(), MAX_BYTES)?;
        database.persist(&target).map_err(|e| e.error)?;
        Ok::<_, AppError>(())
    })
    .await
    .map_err(AppError::internal)??;
    tokio::spawn(async move {
        tokio::time::sleep(KEEP).await;
        let _ = tokio::fs::remove_file(kept).await;
    });
    Ok(id)
}

pub async fn discard(app: &App, id: &str) -> Result<()> {
    let _one_at_a_time = app.importing.lock().await;
    Ok(tokio::fs::remove_file(staged(app, id)?).await?)
}

/// Works through the whole import in one transaction, then keeps it or takes it back. A
/// trial run is therefore exactly what the import will do.
pub async fn run(
    app: &App,
    id: &str,
    choices: &ImportChoices,
    apply: Option<(&Viewer, &ClientInfo)>,
) -> Result<ImportReport> {
    let _one_at_a_time = app.importing.lock().await;
    let path = staged(app, id)?;
    let backup = Backup::open(&path).await?;
    let result = import(app, &backup, id, choices, apply).await;
    backup.close().await;
    if apply.is_some() && result.is_ok() {
        tokio::fs::remove_file(&path).await?;
    }
    result
}

async fn import(
    app: &App,
    backup: &Backup,
    id: &str,
    choices: &ImportChoices,
    apply: Option<(&Viewer, &ClientInfo)>,
) -> Result<ImportReport> {
    let mut tx = app.db.write.begin().await?;
    let matches = matching::find(&mut tx, &backup.items).await?;
    let by_media: HashMap<&str, usize> =
        backup.items.iter().enumerate().map(|(i, item)| (item.media_id.as_str(), i)).collect();
    let by_id: HashMap<&str, usize> =
        backup.items.iter().enumerate().map(|(i, item)| (item.id.as_str(), i)).collect();

    let mut people = settle_people(&mut tx, backup, &matches, choices).await?;
    let wanted: HashMap<String, usize> = people
        .iter()
        .enumerate()
        .filter(|(_, p)| p.action != Action::Skip)
        .map(|(i, p)| (p.source_id.clone(), i))
        .collect();
    let mut touched = HashSet::new();
    let mut left_out = LeftOut::default();
    let now = now_ms();

    for row in &backup.progress {
        let Some(&person) = wanted.get(&row.user_id) else { continue };
        let heard = row.position_s > 0.0 || row.finished;
        if row.podcast {
            left_out.podcast_positions += usize::from(heard);
            continue;
        }
        let Some(&index) = by_media.get(row.media_id.as_str()) else {
            left_out.deleted_books += usize::from(heard || row.reading);
            continue;
        };
        let item = &backup.items[index];
        if row.reading || (heard && !item.has_audio) {
            left_out.ebook_positions += 1;
        }
        if !heard || !item.has_audio {
            continue;
        }
        touched.insert(index);
        let Found::Edition { id, duration_ms, same_length, .. } = matches.of(index) else { continue };
        if !same_length && !row.finished {
            continue;
        }
        let length = duration_ms.unwrap_or(0);
        let position = source::millis(row.position_s);
        let position = match (row.finished, length) {
            // Marked by hand without listening, or another recording: the end is the end.
            (true, 1..) if position == 0 || !same_length => length,
            (_, 1..) => position.min(length),
            _ => position,
        };
        let at = row.updated_at.unwrap_or(0).clamp(0, now);
        let past = Past {
            edition_id: id,
            position_ms: position,
            finished: row.finished,
            at,
            started_at: row.created_at.unwrap_or(at).clamp(0, at),
            finished_at: row.finished.then(|| row.finished_at.unwrap_or(at).clamp(0, now)),
        };
        let person = &mut people[person];
        match progress::bring(&mut tx, person.target()?, &past).await? {
            Brought::Saved => person.positions_saved += 1,
            Brought::AlreadyHere => person.positions_already_here += 1,
            Brought::NewerHere => person.positions_newer_here += 1,
        }
    }

    for mark in &backup.bookmarks {
        let Some(&person) = wanted.get(&mark.user_id) else { continue };
        let Some(&index) = by_id.get(mark.item_id.as_str()) else { continue };
        touched.insert(index);
        let Found::Edition { id, same_length: true, .. } = matches.of(index) else { continue };
        let created = mark.created_at.unwrap_or(now).clamp(0, now);
        let person = &mut people[person];
        let added =
            bookmarks::bring(&mut tx, person.target()?, id, mark.seconds, &mark.title, created).await?;
        person.bookmarks += u64::from(added);
    }

    bring_sessions(&mut tx, backup, &matches, &by_media, &wanted, &mut people, &mut touched).await?;

    let collections =
        bring_lists(&mut tx, backup, &matches, &by_media, &wanted, &mut people, &mut left_out).await?;

    let report = ImportReport {
        id: id.to_owned(),
        applied: apply.is_some(),
        source_version: backup.version.clone(),
        collections,
        folders: folders(&mut tx, backup, &matches).await?,
        books_found: touched.iter().filter(|i| matches!(matches.of(**i), Found::Edition { .. })).count(),
        books_with_problems: touched.iter().filter(|i| problem(matches.of(**i)).is_some()).count(),
        problems: problems(backup, &matches, touched),
        left_out,
        people: people
            .into_iter()
            .map(|mut person| {
                if person.action == Action::Create && apply.is_none() {
                    person.user_id = None;
                }
                person
            })
            .collect(),
    };
    let Some((admin, client)) = apply else {
        tx.rollback().await?;
        return Ok(report);
    };
    // Only when it adds someone: a limit lowered since then must not stop the rest.
    if report.people.iter().any(|p| p.action == Action::Create) {
        crate::instance::check_users(&mut tx).await?;
    }
    tx.commit().await?;
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    for person in report.people.iter().filter(|p| p.action == Action::Create) {
        audit::record(&app.db, actor, "user.created", person.user_id.as_deref(), Some(client)).await;
    }
    audit::record(&app.db, actor, "import.audiobookshelf", Some(id), Some(client)).await;
    Ok(report)
}

impl PersonReport {
    fn target(&self) -> Result<&str> {
        self.user_id.as_deref().ok_or_else(|| AppError::internal("import without an account"))
    }
}

/// Decides which account receives each person's things, making new ones as needed.
async fn settle_people(
    conn: &mut SqliteConnection,
    backup: &Backup,
    matches: &Matches,
    choices: &ImportChoices,
) -> Result<Vec<PersonReport>> {
    let accounts: Vec<(String, String, Role)> =
        sqlx::query_as("SELECT id, username, role FROM users").fetch_all(&mut *conn).await?;
    let by_id: HashMap<&str, Role> = accounts.iter().map(|(id, _, role)| (id.as_str(), *role)).collect();
    // The database compares usernames the same way.
    let by_name: HashMap<String, &str> =
        accounts.iter().map(|(id, name, _)| (name.to_ascii_lowercase(), id.as_str())).collect();
    let mut names: HashSet<String> = by_name.keys().cloned().collect();
    let chosen: HashMap<&str, &PersonChoice> =
        choices.people.iter().map(|c| (c.source_id.as_str(), c)).collect();
    if chosen.keys().any(|id| !backup.people.iter().any(|p| p.id == *id)) {
        return Err(AppError::invalid("person_not_found", "The backup has no such person."));
    }
    // Audiobookshelf tells "ann" from "ANN". Only the closest one is matched by name.
    let mut linked = HashSet::new();
    let exact = |p: &source::Person| accounts.iter().any(|(_, name, _)| *name == p.username);
    let mut order: Vec<&source::Person> = backup.people.iter().collect();
    order.sort_by_key(|p| !exact(p));

    let mut reports = Vec::new();
    for person in order {
        let key = person.username.trim().to_ascii_lowercase();
        let (mut action, mut target) = match chosen.get(person.id.as_str()) {
            Some(PersonChoice { action: Action::Link, user_id, .. }) => {
                let id = user_id.as_deref().filter(|id| by_id.contains_key(id)).ok_or_else(|| {
                    AppError::invalid("user_not_found", "One of those accounts does not exist.")
                })?;
                (Action::Link, Some(id.to_owned()))
            }
            Some(choice) => (choice.action, None),
            None => match by_name.get(&key) {
                Some(id) if linked.insert(*id) => (Action::Link, Some((*id).to_owned())),
                _ => (Action::Create, None),
            },
        };
        let mut role = person.role;
        let (mut notes, mut libraries) = (Vec::new(), None);
        match action {
            Action::Link => role = target.as_deref().and_then(|id| by_id.get(id)).copied().unwrap_or(role),
            Action::Skip => {}
            Action::Create if check_username(&person.username).is_err() => {
                notes.push(PersonNote::InvalidUsername);
                action = Action::Skip;
            }
            Action::Create if !names.insert(key) => {
                notes.push(PersonNote::UsernameTaken);
                action = Action::Skip;
            }
            Action::Create => {
                let seen = person.libraries.as_ref().map(|ids| {
                    let found: BTreeMap<_, _> =
                        ids.iter().filter_map(|id| matches.library_of(id)).map(|l| (l.0, l.1)).collect();
                    found
                });
                target = Some(create(conn, person, seen.as_ref(), &mut notes).await?);
                libraries = seen.map(|found| found.into_values().map(str::to_owned).collect());
            }
        }
        reports.push(PersonReport {
            source_id: person.id.clone(),
            username: person.username.clone(),
            action,
            user_id: target,
            role,
            notes,
            libraries,
            positions_saved: 0,
            positions_already_here: 0,
            positions_newer_here: 0,
            bookmarks: 0,
            listening_sessions: 0,
            playlists: 0,
        });
    }
    reports.sort_by_key(|p: &PersonReport| p.username.to_lowercase());
    Ok(reports)
}

async fn create(
    conn: &mut SqliteConnection,
    person: &source::Person,
    libraries: Option<&BTreeMap<&str, &str>>,
    notes: &mut Vec<PersonNote>,
) -> Result<String> {
    let password = auth::imported_password(person.password_hash.as_deref());
    if password.is_none() {
        notes.push(PersonNote::NeedsPassword);
    }
    if person.limited {
        notes.push(PersonNote::LimitedContent);
    }
    if !person.is_active {
        notes.push(PersonNote::TurnedOff);
    }
    let (id, now) = (new_id(), now_ms());
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, is_active, can_download, can_edit,
                            all_libraries, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
    )
    .bind(&id)
    .bind(person.username.trim())
    .bind(password.unwrap_or(auth::NO_PASSWORD))
    .bind(person.role)
    .bind(person.is_active && !person.limited)
    .bind(person.can_download)
    .bind(person.can_edit)
    .bind(libraries.is_none())
    .bind(now)
    .execute(&mut *conn)
    .await?;
    for library in libraries.into_iter().flat_map(BTreeMap::keys) {
        sqlx::query("INSERT INTO user_libraries (user_id, library_id) VALUES (?, ?)")
            .bind(&id)
            .bind(library)
            .execute(&mut *conn)
            .await?;
    }
    Ok(id)
}

async fn bring_sessions(
    conn: &mut SqliteConnection,
    backup: &Backup,
    matches: &Matches,
    by_media: &HashMap<&str, usize>,
    wanted: &HashMap<String, usize>,
    people: &mut [PersonReport],
    touched: &mut HashSet<usize>,
) -> Result<()> {
    let now = now_ms();
    let mut rows = backup.sessions();
    let mut batch: Vec<source::Session> = Vec::new();
    loop {
        let row = rows.try_next().await.map_err(source::unreadable)?;
        // Rows come one person at a time, so a batch belongs to one.
        let turn = match (&row, batch.first()) {
            (None, _) => true,
            (Some(row), Some(first)) => batch.len() >= 500 || row.user_id != first.user_id,
            (Some(_), None) => false,
        };
        if turn && let Some(first) = batch.first() {
            let person = &mut people[wanted[&first.user_id]];
            let user_id = person.target()?.to_owned();
            let ids: Vec<String> = batch.iter().map(|s| derived_id(&s.id, &user_id)).collect();
            let mut sessions = Vec::with_capacity(batch.len());
            for (session, id) in batch.iter().zip(&ids) {
                let Some(&index) = by_media.get(session.media_id.as_str()) else { continue };
                let Found::Edition { id: edition_id, .. } = matches.of(index) else { continue };
                let updated_at = session.updated_at.unwrap_or(0).clamp(0, now);
                sessions.push(Offline {
                    id,
                    edition_id,
                    device: &session.device,
                    player: session.player.as_deref().unwrap_or("unknown"),
                    day: session.day.as_deref(),
                    start_ms: source::millis(session.start_s),
                    position_ms: source::millis(session.position_s),
                    listened_ms: source::millis(session.listened_s),
                    started_at: session.started_at.unwrap_or(updated_at),
                    updated_at,
                });
            }
            person.listening_sessions += listening::bring(conn, &user_id, &sessions).await?;
            batch.clear();
        }
        let Some(row) = row else { return Ok(()) };
        if !wanted.contains_key(&row.user_id) {
            continue;
        }
        if let Some(&index) = by_media.get(row.media_id.as_str()) {
            touched.insert(index);
            batch.push(row.into_session());
        }
    }
}

/// Collections, and the playlists of people who are being brought over. Returns how many
/// collections changed.
async fn bring_lists(
    conn: &mut SqliteConnection,
    backup: &Backup,
    matches: &Matches,
    by_media: &HashMap<&str, usize>,
    wanted: &HashMap<String, usize>,
    people: &mut [PersonReport],
    left_out: &mut LeftOut,
) -> Result<usize> {
    let mut collections = 0;
    for list in &backup.lists {
        let person = list.owner_id.as_ref().map(|owner| wanted.get(owner).copied());
        let mut owner = None;
        // Which recording it is matters less here than which book.
        let editions: Vec<&str> = list
            .media_ids
            .iter()
            .filter_map(|media| match matches.of(*by_media.get(media.as_str())?) {
                Found::Edition { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let missing = match person {
            Some(None) => true,
            Some(Some(index)) => {
                owner = Some(people[index].target()?.to_owned());
                false
            }
            None => false,
        };
        let id = derived_id(&list.id, owner.as_deref().unwrap_or(""));
        let brought = lists::Brought {
            id: &id,
            owner_id: owner.as_deref(),
            name: &list.name,
            description: list.description.as_deref(),
            created_at: list.created_at.unwrap_or_else(now_ms).clamp(0, now_ms()),
            edition_ids: editions,
        };
        let changed = if missing { None } else { lists::bring(conn, &brought).await? };
        match (person, changed) {
            (None, None) => left_out.collections += 1,
            (Some(_), None) => left_out.playlists += 1,
            (None, Some(true)) => collections += 1,
            (Some(Some(index)), Some(true)) => people[index].playlists += 1,
            _ => {}
        }
    }
    Ok(collections)
}

/// The same session or list brought over twice for the same account gets the same id. The
/// original id is not reused, because it belongs to another server.
fn derived_id(source: &str, user_id: &str) -> String {
    let hash = blake3::hash(json!([source, user_id]).to_string().as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash.as_bytes()[..16]);
    uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()
}

fn problem(found: &Found) -> Option<ProblemReason> {
    match found {
        Found::Edition { same_length: true, .. } => None,
        Found::Edition { .. } => Some(ProblemReason::DifferentLength),
        Found::Several => Some(ProblemReason::Several),
        Found::Nothing => Some(ProblemReason::NotFound),
    }
}

fn problems(backup: &Backup, matches: &Matches, touched: HashSet<usize>) -> Vec<BookProblem> {
    let mut list: Vec<(&Item, ProblemReason)> =
        touched.into_iter().filter_map(|i| Some((&backup.items[i], problem(matches.of(i))?))).collect();
    list.sort_by_key(|(item, _)| (item.title.to_lowercase(), &item.path));
    list.truncate(MAX_NAMED);
    list.into_iter()
        .map(|(item, reason)| BookProblem { title: item.title.clone(), path: item.path.clone(), reason })
        .collect()
}

async fn folders(
    conn: &mut SqliteConnection,
    backup: &Backup,
    matches: &Matches,
) -> Result<Vec<FolderReport>> {
    let locations: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT s.id, s.path, l.name FROM storage_locations s JOIN libraries l ON l.id = s.library_id
         WHERE s.provider = 'local'",
    )
    .fetch_all(conn)
    .await?;
    Ok(backup
        .folders
        .iter()
        .map(|folder| {
            let mut found_in: Vec<FolderMatch> = matches
                .places_of(&folder.id)
                .into_iter()
                .filter_map(|(place, books)| {
                    let (_, path, library) = locations.iter().find(|(id, ..)| *id == place)?;
                    Some(FolderMatch { library: library.clone(), path: path.clone(), books })
                })
                .collect();
            found_in.sort_by_key(|m| std::cmp::Reverse(m.books));
            FolderReport {
                path: folder.path.clone(),
                library: folder.library.clone(),
                books: backup.items.iter().filter(|i| i.folder_id == folder.id && i.has_audio).count(),
                found_in,
            }
        })
        .collect())
}
