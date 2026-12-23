//! Building blocks for changing the catalog. All of them run inside a caller's
//! transaction, and the caller finishes with [`reindex`].

use shelfphonic_media::text;
use sqlx::SqliteConnection;

use crate::db::new_id;

type Result<T> = sqlx::Result<T>;

async fn person(conn: &mut SqliteConnection, name: &str) -> Result<String> {
    // The no-op update makes RETURNING yield the existing row.
    sqlx::query_scalar(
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

pub async fn set_authors(conn: &mut SqliteConnection, work_id: &str, names: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM work_authors WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for (position, name) in names.iter().enumerate() {
        let id = person(conn, name).await?;
        sqlx::query("INSERT OR IGNORE INTO work_authors (work_id, person_id, position) VALUES (?, ?, ?)")
            .bind(work_id)
            .bind(id)
            .bind(position as i64)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn set_narrators(conn: &mut SqliteConnection, edition_id: &str, names: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM edition_narrators WHERE edition_id = ?")
        .bind(edition_id)
        .execute(&mut *conn)
        .await?;
    for (position, name) in names.iter().enumerate() {
        let id = person(conn, name).await?;
        sqlx::query(
            "INSERT OR IGNORE INTO edition_narrators (edition_id, person_id, position) VALUES (?, ?, ?)",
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
    conn: &mut SqliteConnection,
    library_id: &str,
    work_id: &str,
    series: &[(String, Option<String>)],
) -> Result<()> {
    sqlx::query("DELETE FROM work_series WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for (name, sequence) in series {
        let id: String = sqlx::query_scalar(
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
        sqlx::query(
            "INSERT OR IGNORE INTO work_series (work_id, series_id, sequence, sequence_sort)
             VALUES (?, ?, ?, ?)",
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

pub async fn set_genres(conn: &mut SqliteConnection, work_id: &str, names: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM work_genres WHERE work_id = ?").bind(work_id).execute(&mut *conn).await?;
    for name in names {
        let id: String = sqlx::query_scalar(
            "INSERT INTO genres (id, name, name_key) VALUES (?, ?, ?)
             ON CONFLICT (name_key) DO UPDATE SET name_key = excluded.name_key RETURNING id",
        )
        .bind(new_id())
        .bind(name)
        .bind(text::name_key(name))
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query("INSERT OR IGNORE INTO work_genres (work_id, genre_id) VALUES (?, ?)")
            .bind(work_id)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Rebuilds the values derived from a work's relations: author order and search text.
pub async fn reindex(conn: &mut SqliteConnection, work_id: &str) -> Result<()> {
    sqlx::query(
        "UPDATE works SET author_sort = COALESCE(
           (SELECT p.sort_name FROM work_authors a JOIN people p ON p.id = a.person_id
            WHERE a.work_id = works.id ORDER BY a.position LIMIT 1), '')
         WHERE id = ?",
    )
    .bind(work_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM works_fts WHERE rowid = (SELECT seq FROM works WHERE id = ?)")
        .bind(work_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO works_fts (rowid, title, people, series, other)
         SELECT w.seq,
           w.title || ' ' || COALESCE(w.subtitle, ''),
           COALESCE((SELECT group_concat(p.name, ' ') FROM work_authors a
                     JOIN people p ON p.id = a.person_id WHERE a.work_id = w.id), '') || ' ' ||
           COALESCE((SELECT group_concat(p.name, ' ') FROM editions e
                     JOIN edition_narrators n ON n.edition_id = e.id
                     JOIN people p ON p.id = n.person_id WHERE e.work_id = w.id), ''),
           COALESCE((SELECT group_concat(s.name, ' ') FROM work_series x
                     JOIN series s ON s.id = x.series_id WHERE x.work_id = w.id), ''),
           COALESCE((SELECT group_concat(COALESCE(e.isbn, '') || ' ' || COALESCE(e.asin, '') || ' ' ||
                                         COALESCE(e.publisher, ''), ' ')
                     FROM editions e WHERE e.work_id = w.id), '') || ' ' ||
           COALESCE((SELECT group_concat(g.name, ' ') FROM work_genres x
                     JOIN genres g ON g.id = x.genre_id WHERE x.work_id = w.id), '')
         FROM works w WHERE w.id = ?",
    )
    .bind(work_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Removes a work once its last edition is gone.
pub async fn delete_if_empty(conn: &mut SqliteConnection, work_id: &str) -> Result<bool> {
    let done = sqlx::query(
        "DELETE FROM works WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM editions WHERE work_id = ?1)",
    )
    .bind(work_id)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes people, series and genres nothing refers to any more.
pub async fn delete_orphans(conn: &mut SqliteConnection) -> Result<()> {
    for statement in [
        "DELETE FROM series WHERE id NOT IN (SELECT series_id FROM work_series)",
        "DELETE FROM genres WHERE id NOT IN (SELECT genre_id FROM work_genres)",
        "DELETE FROM people WHERE id NOT IN (SELECT person_id FROM work_authors)
                              AND id NOT IN (SELECT person_id FROM edition_narrators)",
    ] {
        sqlx::query(statement).execute(&mut *conn).await?;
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
