//! Building blocks for changing the catalog. All of them run inside a caller's
//! transaction, and the caller finishes with [`reindex`].

use std::fmt::Write;

use crate::db;
use crate::db::Conn;
use shelfphonic_media::text;

use super::search;

use crate::db::new_id;

type Result<T> = sqlx::Result<T>;

async fn person(conn: &mut Conn, name: &str) -> Result<String> {
    // The no-op update makes RETURNING yield the existing row.
    db::query_scalar(
        "INSERT INTO people (id, name, sort_name, name_key) VALUES (?, ?, ?, ?)
         ON CONFLICT (name_key) DO UPDATE SET name_key = excluded.name_key RETURNING id",
    )
    .bind(new_id())
    .bind(name)
    .bind(text::sort_name(name))
    .bind(text::name_key(name))
    .fetch_one(conn)
    .await
}

pub async fn set_authors(conn: &mut Conn, work_id: &str, names: &[String]) -> Result<()> {
    db::query("DELETE FROM work_authors WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for (position, name) in names.iter().enumerate() {
        let id = person(conn, name).await?;
        db::query(
            "INSERT INTO work_authors (work_id, person_id, position) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(work_id)
        .bind(id)
        .bind(position as i64)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn set_narrators(conn: &mut Conn, edition_id: &str, names: &[String]) -> Result<()> {
    db::query("DELETE FROM edition_narrators WHERE edition_id = ?")
        .bind(edition_id)
        .execute(&mut *conn)
        .await?;
    for (position, name) in names.iter().enumerate() {
        let id = person(conn, name).await?;
        db::query(
            "INSERT INTO edition_narrators (edition_id, person_id, position) VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(edition_id)
        .bind(id)
        .bind(position as i64)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The number a sequence sorts by: "2.5" is 2.5 and "1-3" is 1.
fn sequence_sort(sequence: &str) -> Option<f64> {
    let end = sequence.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(sequence.len());
    sequence[..end].parse().ok()
}

pub async fn set_series(
    conn: &mut Conn,
    library_id: &str,
    work_id: &str,
    series: &[(String, Option<String>)],
) -> Result<()> {
    db::query("DELETE FROM work_series WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for (name, sequence) in series {
        let id: String = db::query_scalar(
            "INSERT INTO series (id, library_id, name, sort_name, name_key) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (library_id, name_key) DO UPDATE SET name_key = excluded.name_key RETURNING id",
        )
        .bind(new_id())
        .bind(library_id)
        .bind(name)
        .bind(text::sort_title(name))
        .bind(text::name_key(name))
        .fetch_one(&mut *conn)
        .await?;
        db::query(
            "INSERT INTO work_series (work_id, series_id, sequence, sequence_sort)
             VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(work_id)
        .bind(id)
        .bind(sequence)
        .bind(sequence.as_deref().and_then(sequence_sort))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn set_genres(conn: &mut Conn, work_id: &str, names: &[String]) -> Result<()> {
    db::query("DELETE FROM work_genres WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for name in names {
        let id: String = db::query_scalar(
            "INSERT INTO genres (id, name, name_key) VALUES (?, ?, ?)
             ON CONFLICT (name_key) DO UPDATE SET name_key = excluded.name_key RETURNING id",
        )
        .bind(new_id())
        .bind(name)
        .bind(text::name_key(name))
        .fetch_one(&mut *conn)
        .await?;
        db::query("INSERT INTO work_genres (work_id, genre_id) VALUES (?, ?) ON CONFLICT DO NOTHING")
            .bind(work_id)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Rebuilds the values derived from a work's relations: author order and search text.
pub async fn reindex(conn: &mut Conn, work_id: &str) -> Result<()> {
    db::query(
        "UPDATE works SET author_sort = COALESCE(
           (SELECT p.sort_name FROM work_authors a JOIN people p ON p.id = a.person_id
            WHERE a.work_id = works.id ORDER BY a.position LIMIT 1), '')
         WHERE id = ?",
    )
    .bind(work_id)
    .execute(&mut *conn)
    .await?;
    index_search(conn, work_id).await
}

/// The words a work is found by: its title, people, series and the rest.
macro_rules! document {
    () => {
        "SELECT w.seq,
           w.title || ' ' || COALESCE(w.subtitle, ''),
           COALESCE((SELECT string_agg(p.name, ' ') FROM work_authors a
                     JOIN people p ON p.id = a.person_id WHERE a.work_id = w.id), '') || ' ' ||
           COALESCE((SELECT string_agg(p.name, ' ') FROM editions e
                     JOIN edition_narrators n ON n.edition_id = e.id
                     JOIN people p ON p.id = n.person_id WHERE e.work_id = w.id), ''),
           COALESCE((SELECT string_agg(s.name, ' ') FROM work_series x
                     JOIN series s ON s.id = x.series_id WHERE x.work_id = w.id), ''),
           COALESCE((SELECT string_agg(COALESCE(e.isbn, '') || ' ' || COALESCE(e.asin, '') || ' ' ||
                                       COALESCE(e.publisher, ''), ' ')
                     FROM editions e WHERE e.work_id = w.id), '') || ' ' ||
           COALESCE((SELECT string_agg(g.name, ' ') FROM work_genres x
                     JOIN genres g ON g.id = x.genre_id WHERE x.work_id = w.id), '')
         FROM works w WHERE w.id = ?"
    };
}

/// Puts a work into the full-text index again.
pub(crate) async fn index_search(conn: &mut Conn, work_id: &str) -> Result<()> {
    db::query("DELETE FROM works_fts WHERE rowid = (SELECT seq FROM works WHERE id = ?)")
        .bind(work_id)
        .execute(&mut *conn)
        .await?;
    if !conn.is_postgres() {
        db::query(concat!("INSERT INTO works_fts (rowid, title, people, series, other) ", document!()))
            .bind(work_id)
            .execute(&mut *conn)
            .await?;
        return Ok(());
    }
    // PostgreSQL's own parser splits words differently, so they are split here.
    let found: Option<(i64, String, String, String, String)> =
        db::query_as(document!()).bind(work_id).fetch_optional(&mut *conn).await?;
    if let Some((seq, title, people, series, other)) = found {
        db::query("INSERT INTO works_fts (rowid, doc) VALUES (?, CAST(? AS tsvector))")
            .bind(seq)
            .bind(tsvector([(&title, 'A'), (&people, 'B'), (&series, 'C'), (&other, 'D')]))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// A `tsvector` literal from text and the weight it carries.
fn tsvector(parts: [(&str, char); 4]) -> String {
    let mut out = String::new();
    // The highest position PostgreSQL keeps.
    let mut positions = (1..16383).chain(std::iter::repeat(16383));
    for (text, weight) in parts {
        for (word, position) in search::tokens(text).zip(positions.by_ref()) {
            let _ = write!(out, "'{word}':{position}{weight} ");
        }
    }
    out
}

/// Removes a work once its last edition is gone.
pub async fn delete_if_empty(conn: &mut Conn, work_id: &str) -> Result<bool> {
    let done = db::query(
        "DELETE FROM works WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM editions WHERE work_id = ?1)",
    )
    .bind(work_id)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes people, series and genres nothing refers to any more.
pub async fn delete_orphans(conn: &mut Conn) -> Result<()> {
    for statement in [
        "DELETE FROM series WHERE id NOT IN (SELECT series_id FROM work_series)",
        "DELETE FROM genres WHERE id NOT IN (SELECT genre_id FROM work_genres)",
        "DELETE FROM people WHERE id NOT IN (SELECT person_id FROM work_authors)
                              AND id NOT IN (SELECT person_id FROM edition_narrators)",
    ] {
        db::query(statement).execute(&mut *conn).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::sequence_sort;

    #[test]
    fn sequences_sort_as_numbers() {
        assert_eq!(sequence_sort("2.5"), Some(2.5));
        assert_eq!(sequence_sort("1-3"), Some(1.0));
        assert_eq!(sequence_sort("Prequel"), None);
    }
}
