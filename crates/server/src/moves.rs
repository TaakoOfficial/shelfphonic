//! Keeps saved places with the audio they point at when a book's tracks are reordered, added,
//! removed, merged or split. See docs/decisions/0042-audiobook-tools.md.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::db;
use crate::db::{Conn, Pool, now_ms};

/// A file and its length, as far as it is known.
pub type Track = (String, Option<i64>);

/// A file whose length changed by more than this has other audio in it.
const SAME_LENGTH_MS: i64 = 2000;

/// When a client learned the order of the tracks that its times are in.
#[derive(Debug, Clone, Copy)]
pub enum Since {
    /// The edition's `layout` number it was given.
    Layout(i64),
    /// A time by the server's clock: every later change is news to it.
    Time(i64),
}

struct Laid<'a> {
    id: &'a str,
    start: i64,
    length: i64,
}

impl Laid<'_> {
    fn end(&self) -> i64 {
        self.start + self.length
    }
}

/// Puts files end to end. A length that could not be read is taken from the other layout,
/// so that a file being unreadable for one scan moves nothing.
fn lay<'a>(tracks: &'a [Track], other: &[Track]) -> Vec<Laid<'a>> {
    let known: HashMap<&str, i64> = other.iter().filter_map(|(id, ms)| Some((id.as_str(), (*ms)?))).collect();
    let mut at = 0;
    tracks
        .iter()
        .map(|(id, ms)| {
            let length = ms.or_else(|| known.get(id.as_str()).copied()).unwrap_or(0).max(0);
            let laid = Laid { id, start: at, length };
            at += length;
            laid
        })
        .collect()
}

/// Where the audio that was at `ms` in the `old` layout is in the `new` one.
///
/// A time in a file that is still there goes where the file went. A time in one that is gone,
/// as when tracks are merged or split, keeps its distance from the file before it, without
/// running into the next file that stayed.
pub fn translate(old: &[Track], new: &[Track], ms: i64) -> i64 {
    let before = lay(old, new);
    let after = lay(new, old);
    let by_id: HashMap<&str, &Laid> = after.iter().map(|f| (f.id, f)).collect();
    let stayed =
        |f: &Laid| by_id.get(f.id).copied().filter(|n| (n.length - f.length).abs() <= SAME_LENGTH_MS);
    let Some(index) = before.iter().rposition(|f| f.length > 0 && f.start <= ms) else { return ms };
    let file = &before[index];
    if let Some(now) = stayed(file) {
        return now.start + (ms - file.start).min(file.length).min(now.length);
    }
    let (from, to) =
        before[..index].iter().rev().find_map(|f| stayed(f).map(|n| (f.end(), n.end()))).unwrap_or((0, 0));
    let total = after.last().map_or(0, Laid::end);
    let next = before[index + 1..].iter().find_map(|f| stayed(f).map(|n| n.start));
    let room = next.filter(|&start| start >= to).unwrap_or(total) - to;
    to + (ms - from).clamp(0, room.max(0))
}

fn changed(old: &[Track], new: &[Track]) -> bool {
    let shape =
        |tracks, other| lay(tracks, other).iter().map(|f| (f.id.to_owned(), f.length)).collect::<Vec<_>>();
    !old.is_empty() && shape(old, new) != shape(new, old)
}

/// An edition's files in playing order.
pub async fn layout(conn: &mut Conn, edition_id: &str) -> sqlx::Result<Vec<Track>> {
    db::query_as("SELECT id, duration_ms FROM media_files WHERE edition_id = ? ORDER BY position")
        .bind(edition_id)
        .fetch_all(conn)
        .await
}

fn encode(tracks: &[Track]) -> sqlx::Result<String> {
    serde_json::to_string(tracks).map_err(|error| sqlx::Error::Encode(error.into()))
}

fn decode(text: &str) -> sqlx::Result<Vec<Track>> {
    serde_json::from_str(text).map_err(|error| sqlx::Error::Decode(error.into()))
}

/// Call in the transaction that changed an edition's files. Moves every account's place,
/// bookmarks and history, and remembers the old order for clients that still have it.
///
/// `updated_at` is left alone: nobody was anywhere new (docs/decisions/0006-progress.md).
pub async fn apply(conn: &mut Conn, edition_id: &str, old: &[Track]) -> sqlx::Result<()> {
    let new = layout(conn, edition_id).await?;
    if !changed(old, &new) {
        return Ok(());
    }
    db::query(
        "INSERT INTO track_moves (edition_id, revision, made_at, old_tracks, new_tracks)
         SELECT ?1, COALESCE(MAX(revision), 0) + 1, ?2, ?3, ?4 FROM track_moves WHERE edition_id = ?1",
    )
    .bind(edition_id)
    .bind(now_ms())
    .bind(encode(old)?)
    .bind(encode(&new)?)
    .execute(&mut *conn)
    .await?;

    // The very start stays the start: it means "not begun", not a place in the first file.
    let place = |ms: i64| if ms > 0 { translate(old, &new, ms) } else { ms };

    let places: Vec<(String, i64)> =
        db::query_as("SELECT user_id, position_ms FROM progress WHERE edition_id = ?")
            .bind(edition_id)
            .fetch_all(&mut *conn)
            .await?;
    for (user, position) in places {
        if place(position) != position {
            db::query("UPDATE progress SET position_ms = ? WHERE user_id = ? AND edition_id = ?")
                .bind(place(position))
                .bind(user)
                .bind(edition_id)
                .execute(&mut *conn)
                .await?;
        }
    }

    let sessions: Vec<(String, i64, i64)> =
        db::query_as("SELECT id, start_ms, position_ms FROM listening_sessions WHERE edition_id = ?")
            .bind(edition_id)
            .fetch_all(&mut *conn)
            .await?;
    for (id, start, position) in sessions {
        if (place(start), place(position)) != (start, position) {
            db::query("UPDATE listening_sessions SET start_ms = ?, position_ms = ? WHERE id = ?")
                .bind(place(start))
                .bind(place(position))
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }

    let marks: Vec<(String, i64, String, i64)> = db::query_as(
        "SELECT user_id, seconds, title, created_at FROM bookmarks WHERE edition_id = ?
         ORDER BY user_id, seconds",
    )
    .bind(edition_id)
    .fetch_all(&mut *conn)
    .await?;
    db::query("DELETE FROM bookmarks WHERE edition_id = ?").bind(edition_id).execute(&mut *conn).await?;
    let mut taken = BTreeSet::new();
    for (user, seconds, title, created_at) in marks {
        let mut moved = bookmark_second(old, &new, seconds);
        // Two that land on the same second are both kept.
        while !taken.insert((user.clone(), moved)) {
            moved += 1;
        }
        db::query(
            "INSERT INTO bookmarks (user_id, edition_id, seconds, title, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(user)
        .bind(edition_id)
        .bind(moved)
        .bind(title)
        .bind(created_at)
        .execute(&mut *conn)
        .await?;
    }

    // What was removed moves too, so that a change sent late still finds it.
    let removals: Vec<(String, i64, i64)> =
        db::query_as("SELECT user_id, seconds, removed_at FROM bookmark_removals WHERE edition_id = ?")
            .bind(edition_id)
            .fetch_all(&mut *conn)
            .await?;
    db::query("DELETE FROM bookmark_removals WHERE edition_id = ?")
        .bind(edition_id)
        .execute(&mut *conn)
        .await?;
    let mut removed = BTreeMap::new();
    for (user, seconds, at) in removals {
        let latest = removed.entry((user, bookmark_second(old, &new, seconds))).or_insert(at);
        *latest = at.max(*latest);
    }
    for ((user, seconds), at) in removed {
        db::query(
            "INSERT INTO bookmark_removals (user_id, edition_id, seconds, removed_at) VALUES (?, ?, ?, ?)",
        )
        .bind(user)
        .bind(edition_id)
        .bind(seconds)
        .bind(at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Bookmarks are whole seconds, rounded down. The middle of the second says which file was
/// meant when a file begins part of the way through one.
fn bookmark_second(old: &[Track], new: &[Track], seconds: i64) -> i64 {
    let ms = seconds.saturating_mul(1000).saturating_add(500);
    translate(old, new, ms) / 1000
}

/// The changes a client has not heard of, oldest first.
async fn since(pool: &Pool, edition_id: &str, since: Since) -> sqlx::Result<Vec<(Vec<Track>, Vec<Track>)>> {
    let (sql, after) = match since {
        Since::Layout(revision) => (
            "SELECT old_tracks, new_tracks FROM track_moves WHERE edition_id = ? AND revision > ?
             ORDER BY revision",
            revision,
        ),
        Since::Time(at) => (
            "SELECT old_tracks, new_tracks FROM track_moves WHERE edition_id = ? AND made_at > ?
             ORDER BY revision",
            at,
        ),
    };
    let rows: Vec<(String, String)> = db::query_as(sql).bind(edition_id).bind(after).fetch_all(pool).await?;
    rows.iter().map(|(old, new)| Ok((decode(old)?, decode(new)?))).collect()
}

/// Brings a position reported by a client up to the present order of the tracks.
pub async fn current(pool: &Pool, edition_id: &str, known: Since, ms: i64) -> sqlx::Result<i64> {
    let moves = since(pool, edition_id, known).await?;
    Ok(moves.iter().fold(ms, |ms, (old, new)| if ms > 0 { translate(old, new, ms) } else { ms }))
}

/// The same for a bookmark.
pub async fn current_second(pool: &Pool, edition_id: &str, known: Since, seconds: i64) -> sqlx::Result<i64> {
    let moves = since(pool, edition_id, known).await?;
    Ok(moves.iter().fold(seconds, |s, (old, new)| bookmark_second(old, new, s)))
}

/// The files of an edition as they were ordered at `started_at`, if they have changed
/// since. A player that began then goes on asking for tracks by their number in that order.
pub async fn order_at(pool: &Pool, edition_id: &str, started_at: i64) -> sqlx::Result<Option<Vec<Track>>> {
    Ok(since(pool, edition_id, Since::Time(started_at)).await?.into_iter().next().map(|(old, _)| old))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(files: &[(&str, i64)]) -> Vec<Track> {
        files.iter().map(|&(id, ms)| (id.to_owned(), Some(ms))).collect()
    }

    fn all(old: &[Track], new: &[Track], times: &[i64]) -> Vec<i64> {
        times.iter().map(|&t| translate(old, new, t)).collect()
    }

    #[test]
    fn times_follow_reordered_files() {
        let old = tracks(&[("a", 10_000), ("b", 20_000), ("c", 30_000)]);
        let new = tracks(&[("c", 30_000), ("a", 10_000), ("b", 20_000)]);
        assert_eq!(all(&old, &new, &[1, 9_999, 10_000, 29_999, 30_000]), [30_001, 39_999, 40_000, 59_999, 0]);
        // The end of the book is the end of what was last.
        assert_eq!(translate(&old, &new, 60_000), 30_000);
    }

    #[test]
    fn merged_and_split_tracks_keep_the_time_into_the_book() {
        let three = tracks(&[("a", 10_000), ("b", 20_000), ("c", 30_000)]);
        let merged = tracks(&[("a", 10_000), ("bc", 50_000)]);
        assert_eq!(all(&three, &merged, &[5_000, 15_000, 45_000]), [5_000, 15_000, 45_000]);
        assert_eq!(all(&merged, &three, &[5_000, 45_000]), [5_000, 45_000]);
        // Split, keeping the first part's name.
        let one = tracks(&[("a", 60_000)]);
        let parts = tracks(&[("a", 30_000), ("z", 30_000)]);
        assert_eq!(all(&one, &parts, &[20_000, 45_000]), [20_000, 45_000]);
    }

    #[test]
    fn removed_and_added_files_shift_what_follows() {
        let old = tracks(&[("a", 10_000), ("b", 20_000), ("c", 30_000)]);
        let without = tracks(&[("a", 10_000), ("c", 30_000)]);
        assert_eq!(all(&old, &without, &[15_000, 35_000]), [10_000, 15_000]);
        let intro = tracks(&[("i", 5_000), ("a", 10_000), ("b", 20_000), ("c", 30_000)]);
        assert_eq!(all(&old, &intro, &[1_000, 35_000]), [6_000, 40_000]);
    }

    #[test]
    fn an_unreadable_file_moves_nothing() {
        let old = tracks(&[("a", 10_000), ("b", 20_000), ("c", 30_000)]);
        let mut unread = old.clone();
        unread[1].1 = None;
        assert!(!changed(&old, &unread));
        assert!(!changed(&unread, &old));
        assert!(changed(&old, &tracks(&[("b", 20_000), ("a", 10_000), ("c", 30_000)])));
        assert!(!changed(&[], &old), "a new book has nothing to move");
    }

    #[test]
    fn a_bookmark_at_the_start_of_a_file_stays_in_it() {
        let old = tracks(&[("a", 10_500), ("b", 20_000)]);
        let new = tracks(&[("b", 20_000), ("a", 10_500)]);
        // Second 10 is where b begins, though half of it belongs to a.
        assert_eq!(bookmark_second(&old, &new, 10), 0);
        assert_eq!(bookmark_second(&old, &new, 0), 20);
    }
}
