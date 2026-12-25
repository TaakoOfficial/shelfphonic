//! Copying every row from one database to the other, whichever way. The PostgreSQL side says
//! what the tables and columns are, so a new migration needs nothing here. The search index
//! is not copied but built again, as each engine has its own.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, bail};
use futures::TryStreamExt;
use sqlx::AssertSqlSafe;

use super::{Conn, QueryBuilder, Row, query, query_as, query_scalar};
use crate::catalog::write;

/// Placeholders a batch of rows may hold, within what both databases take.
const MOST_VALUES: usize = 30_000;
const MOST_ROWS: usize = 500;

#[derive(Clone, Copy)]
enum Kind {
    Whole,
    Real,
    Text,
    Bytes,
    YesNo,
}

enum Cell {
    Whole(Option<i64>),
    Real(Option<f64>),
    Text(Option<String>),
    Bytes(Option<Vec<u8>>),
    YesNo(Option<bool>),
}

struct Table {
    name: String,
    columns: Vec<(String, Kind)>,
    /// Columns that number themselves, which must go on after the copied numbers.
    numbered: Vec<String>,
}

pub(super) async fn all(from: &mut Conn, to: &mut Conn) -> anyhow::Result<()> {
    let mut tables = tables(if from.is_postgres() { from } else { to }).await?;
    // Only Shelfphonic's own: an extension or a monitoring tool may keep tables there too.
    let sqlite = if from.is_postgres() { &mut *to } else { &mut *from };
    let ours: Vec<String> =
        query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'").fetch_all(sqlite).await?;
    tables.retain(|table| ours.contains(&table.name));
    // Children first, so that nothing is removed by another table's cascade unseen.
    for table in tables.iter().rev() {
        query(AssertSqlSafe(format!("DELETE FROM \"{}\"", table.name))).execute(&mut *to).await?;
    }
    for table in &tables {
        rows(from, to, table).await.with_context(|| format!("could not copy the table {}", table.name))?;
    }
    let works: Vec<String> = query_scalar("SELECT id FROM works ORDER BY seq").fetch_all(&mut *to).await?;
    for work in works {
        write::index_search(to, &work).await?;
    }
    if to.is_postgres() {
        for table in &tables {
            for column in &table.numbered {
                query(AssertSqlSafe(format!(
                    "SELECT setval(pg_get_serial_sequence('{0}', '{column}'),
                                   COALESCE(MAX(\"{column}\"), 0) + 1, false) FROM \"{0}\"",
                    table.name
                )))
                .execute(&mut *to)
                .await?;
            }
        }
    }
    Ok(())
}

async fn rows(from: &mut Conn, to: &mut Conn, table: &Table) -> anyhow::Result<()> {
    // Quoted, as some names are words of one dialect or the other.
    let names = table.columns.iter().map(|c| format!("\"{}\"", c.0)).collect::<Vec<_>>().join(", ");
    let per_batch = (MOST_VALUES / table.columns.len()).clamp(1, MOST_ROWS);
    let mut found = query(AssertSqlSafe(format!("SELECT {names} FROM \"{}\"", table.name))).fetch(from);
    let mut batch = Vec::with_capacity(per_batch);
    loop {
        let row = found.try_next().await?;
        let done = row.is_none();
        if let Some(row) = row {
            batch.push(read(&row, &table.columns)?);
        }
        if batch.len() == per_batch || (done && !batch.is_empty()) {
            write_batch(to, table, &names, std::mem::take(&mut batch)).await?;
        }
        if done {
            return Ok(());
        }
    }
}

fn read(row: &Row, columns: &[(String, Kind)]) -> sqlx::Result<Vec<Cell>> {
    columns
        .iter()
        .enumerate()
        .map(|(i, (_, kind))| {
            Ok(match kind {
                Kind::Whole => Cell::Whole(row.try_get(i)?),
                Kind::Real => Cell::Real(row.try_get(i)?),
                Kind::Text => Cell::Text(row.try_get(i)?),
                Kind::Bytes => Cell::Bytes(row.try_get(i)?),
                Kind::YesNo => Cell::YesNo(row.try_get(i)?),
            })
        })
        .collect()
}

async fn write_batch(to: &mut Conn, table: &Table, names: &str, rows: Vec<Vec<Cell>>) -> sqlx::Result<()> {
    let mut insert = QueryBuilder::new(format_args!("INSERT INTO \"{}\" ({names}) ", table.name));
    insert.push_values(rows, |mut row, cells| {
        for cell in cells {
            match cell {
                Cell::Whole(value) => row.push_bind(value),
                Cell::Real(value) => row.push_bind(value),
                Cell::Text(value) => row.push_bind(value),
                Cell::Bytes(value) => row.push_bind(value),
                Cell::YesNo(value) => row.push_bind(value),
            };
        }
    });
    insert.build().execute(to).await?;
    Ok(())
}

/// The tables in an order in which each comes after those it points at.
async fn tables(postgres: &mut Conn) -> anyhow::Result<Vec<Table>> {
    let columns: Vec<(String, String, String, bool)> = query_as(
        "SELECT CAST(c.table_name AS text), CAST(c.column_name AS text), CAST(c.data_type AS text),
                c.is_identity = 'YES'
         FROM information_schema.columns c JOIN information_schema.tables t
           ON t.table_schema = c.table_schema AND t.table_name = c.table_name
         WHERE c.table_schema = current_schema() AND t.table_type = 'BASE TABLE'
           AND c.table_name NOT IN ('_sqlx_migrations', 'works_fts', 'works_terms')
         ORDER BY c.table_name, c.ordinal_position",
    )
    .fetch_all(&mut *postgres)
    .await?;
    let points_at: Vec<(String, String)> = query_as(
        "SELECT CAST(c.relname AS text), CAST(p.relname AS text)
         FROM pg_constraint k
         JOIN pg_class c ON c.oid = k.conrelid JOIN pg_class p ON p.oid = k.confrelid
         JOIN pg_namespace n ON n.oid = k.connamespace
         WHERE k.contype = 'f' AND n.nspname = current_schema()",
    )
    .fetch_all(&mut *postgres)
    .await?;

    let mut tables: BTreeMap<String, Table> = BTreeMap::new();
    for (name, column, kind, numbered) in columns {
        let kind = match kind.as_str() {
            "bigint" => Kind::Whole,
            "double precision" => Kind::Real,
            "text" => Kind::Text,
            "bytea" => Kind::Bytes,
            "boolean" => Kind::YesNo,
            other => bail!("{name}.{column} is of a type that can't be copied: {other}"),
        };
        let table = tables.entry(name.clone()).or_insert_with(|| Table {
            name,
            columns: Vec::new(),
            numbered: Vec::new(),
        });
        if numbered {
            table.numbered.push(column.clone());
        }
        table.columns.push((column, kind));
    }

    let mut ordered = Vec::with_capacity(tables.len());
    let mut placed = BTreeSet::new();
    while !tables.is_empty() {
        let ready: Vec<String> = tables
            .keys()
            .filter(|name| {
                points_at.iter().all(|(from, to)| from != *name || to == *name || placed.contains(to))
            })
            .cloned()
            .collect();
        if ready.is_empty() {
            bail!("the tables point at each other in a circle");
        }
        for name in ready {
            ordered.extend(tables.remove(&name));
            placed.insert(name);
        }
    }
    Ok(ordered)
}
