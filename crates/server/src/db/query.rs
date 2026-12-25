//! Queries that run on either database. This stands where SQLx would: `query`, `query_as`,
//! `query_scalar`, a builder, pools and transactions that each hold one of the two drivers.
//! SQL is written once, in SQLite's form; see [`translate`] for what is changed for
//! PostgreSQL, and docs/decisions/0045-postgresql.md for why.

use std::fmt::{Display, Write};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use futures::stream::{BoxStream, StreamExt, TryStreamExt};
use sqlx::error::BoxDynError;
use sqlx::postgres::{PgArgumentBuffer, PgArguments, PgRow, Postgres};
use sqlx::sqlite::{Sqlite, SqliteArguments, SqliteRow};
use sqlx::{Arguments, AssertSqlSafe, Decode, Encode, FromRow, PgPool, SqlitePool, Type};

/// The lock every writer on PostgreSQL holds until its transaction ends, so that writers
/// follow one another as they do in SQLite. Advisory locks belong to one database.
pub const WRITER_LOCK: i64 = 0x5348_454C_4601;

const BEGIN_WRITING: &str = "BEGIN; SELECT pg_advisory_xact_lock(91569865377281)";

/// A statement, with its own PostgreSQL form where translating it is not enough.
pub struct Sql {
    sqlite: Text,
    postgres: Option<Text>,
}

enum Text {
    Static(&'static str),
    Built(String),
}

impl Text {
    fn as_str(&self) -> &str {
        match self {
            Self::Static(text) => text,
            Self::Built(text) => text,
        }
    }
}

impl From<&'static str> for Sql {
    fn from(sql: &'static str) -> Self {
        Self { sqlite: Text::Static(sql), postgres: None }
    }
}

/// Text assembled at run time, which the caller vouches for.
impl From<AssertSqlSafe<String>> for Sql {
    fn from(sql: AssertSqlSafe<String>) -> Self {
        Self { sqlite: Text::Built(sql.0), postgres: None }
    }
}

/// For the few statements that differ by more than [`translate`] changes.
pub fn either(sqlite: &'static str, postgres: &'static str) -> Sql {
    Sql { sqlite: Text::Static(sqlite), postgres: Some(Text::Static(postgres)) }
}

impl Sql {
    fn for_sqlite(&self) -> AssertSqlSafe<String> {
        AssertSqlSafe(self.sqlite.as_str().to_owned())
    }

    fn for_postgres(&self) -> AssertSqlSafe<String> {
        AssertSqlSafe(translate(self.postgres.as_ref().unwrap_or(&self.sqlite).as_str()))
    }
}

/// Numbers the `?` placeholders as PostgreSQL wants them and makes `LIKE` ignore case, as it
/// does in SQLite. Text in quotes and comments is left alone.
pub fn translate(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut chars = sql.char_indices().peekable();
    let mut highest = 0u32;
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' | '"' => {
                out.push(c);
                for (_, next) in chars.by_ref() {
                    out.push(next);
                    if next == c {
                        break;
                    }
                }
            }
            '-' if sql[at..].starts_with("--") => {
                out.push(c);
                for (_, next) in chars.by_ref() {
                    out.push(next);
                    if next == '\n' {
                        break;
                    }
                }
            }
            '?' => {
                let mut number = 0u32;
                while let Some((_, digit)) = chars.peek().copied() {
                    let Some(value) = digit.to_digit(10) else { break };
                    number = number * 10 + value;
                    chars.next();
                }
                if number == 0 {
                    number = highest + 1;
                }
                highest = highest.max(number);
                let _ = write!(out, "${number}");
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let mut word = String::from(c);
                while let Some((_, next)) = chars.peek().copied() {
                    if !(next.is_alphanumeric() || next == '_') {
                        break;
                    }
                    word.push(next);
                    chars.next();
                }
                out.push_str(if word == "LIKE" { "ILIKE" } else { &word });
            }
            c => out.push(c),
        }
    }
    out
}

/// A value kept as JSON in a text column. It also reads what PostgreSQL's JSON functions
/// make, which SQLx's own type does not do both of.
pub struct Json<T>(pub T);

impl<T> Type<Sqlite> for Json<T> {
    fn type_info() -> <Sqlite as sqlx::Database>::TypeInfo {
        <str as Type<Sqlite>>::type_info()
    }

    fn compatible(ty: &<Sqlite as sqlx::Database>::TypeInfo) -> bool {
        <str as Type<Sqlite>>::compatible(ty)
    }
}

impl<T> Type<Postgres> for Json<T> {
    fn type_info() -> <Postgres as sqlx::Database>::TypeInfo {
        <str as Type<Postgres>>::type_info()
    }

    fn compatible(ty: &<Postgres as sqlx::Database>::TypeInfo) -> bool {
        <str as Type<Postgres>>::compatible(ty) || <sqlx::types::Json<()> as Type<Postgres>>::compatible(ty)
    }
}

impl<'r, T: serde::de::DeserializeOwned> Decode<'r, Sqlite> for Json<T> {
    fn decode(value: <Sqlite as sqlx::Database>::ValueRef<'r>) -> Result<Self, BoxDynError> {
        let text = <String as Decode<Sqlite>>::decode(value)?;
        Ok(Self(serde_json::from_str(&text)?))
    }
}

impl<'r, T: serde::de::DeserializeOwned> Decode<'r, Postgres> for Json<T> {
    fn decode(value: <Postgres as sqlx::Database>::ValueRef<'r>) -> Result<Self, BoxDynError> {
        // `json` and `text` both arrive as their text; `jsonb`, which no column is, would not.
        let text = <&str as Decode<Postgres>>::decode(value)?;
        Ok(Self(serde_json::from_str(text)?))
    }
}

macro_rules! read_from_json {
    ($($ty:ty),*) => {$(
        impl From<Json<$ty>> for $ty {
            fn from(json: Json<$ty>) -> Self {
                json.0
            }
        }
    )*};
}

read_from_json!(serde_json::Value, Vec<String>, crate::catalog::rules::Rules);

/// The values of a statement, encoded for both databases as they are bound, so that a type
/// only one of them takes does not compile.
#[derive(Default)]
struct Args {
    sqlite: SqliteArguments,
    postgres: PgArguments,
    failed: Option<BoxDynError>,
}

/// A value both databases take.
pub trait Value<'t>:
    Encode<'t, Sqlite> + Type<Sqlite> + Encode<'t, Postgres> + Type<Postgres> + Clone
{
}

impl<'t, T> Value<'t> for T where
    T: Encode<'t, Sqlite> + Type<Sqlite> + Encode<'t, Postgres> + Type<Postgres> + Clone
{
}

/// PostgreSQL's text cannot hold the character NUL, which SQLite's can, and which a file's
/// tags or a request may carry. Text that has one is stored with U+FFFD in its place. It is
/// not left out, so that no name turns into another.
fn without_nul<'t, T: Value<'t>>(value: &T) -> Option<String> {
    if <T as Type<Postgres>>::type_info() != <str as Type<Postgres>>::type_info() {
        return None;
    }
    let mut encoded = PgArgumentBuffer::default();
    // A failure is reported when the value itself is added.
    let _ = <T as Encode<Postgres>>::encode_by_ref(value, &mut encoded).ok()?;
    if !encoded.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&encoded).replace('\0', "\u{fffd}"))
}

impl Args {
    fn add<'t, T: Value<'t>>(&mut self, value: T) {
        if let Err(error) = Arguments::add(&mut self.sqlite, value.clone()) {
            self.failed.get_or_insert(error);
        }
        let added = match without_nul(&value) {
            Some(text) => Arguments::add(&mut self.postgres, text),
            None => Arguments::add(&mut self.postgres, value),
        };
        if let Err(error) = added {
            self.failed.get_or_insert(error);
        }
    }

    fn add_either<'t, A, B>(&mut self, sqlite: A, postgres: B)
    where
        A: Encode<'t, Sqlite> + Type<Sqlite>,
        B: Encode<'t, Postgres> + Type<Postgres>,
    {
        if let Err(error) = Arguments::add(&mut self.sqlite, sqlite) {
            self.failed.get_or_insert(error);
        }
        if let Err(error) = Arguments::add(&mut self.postgres, postgres) {
            self.failed.get_or_insert(error);
        }
    }

    fn checked(&mut self) -> sqlx::Result<()> {
        self.failed.take().map_or(Ok(()), |error| Err(sqlx::Error::Encode(error)))
    }
}

/// A type that can be read from a row of either database.
pub trait Record: for<'r> FromRow<'r, SqliteRow> + for<'r> FromRow<'r, PgRow> + Send + Unpin {}

impl<T> Record for T where T: for<'r> FromRow<'r, SqliteRow> + for<'r> FromRow<'r, PgRow> + Send + Unpin {}

pub enum Row {
    Sqlite(SqliteRow),
    Postgres(PgRow),
}

impl Row {
    pub fn try_get<'r, T>(&'r self, index: usize) -> sqlx::Result<T>
    where
        T: Decode<'r, Sqlite> + Type<Sqlite> + Decode<'r, Postgres> + Type<Postgres>,
    {
        match self {
            Self::Sqlite(row) => sqlx::Row::try_get(row, index),
            Self::Postgres(row) => sqlx::Row::try_get(row, index),
        }
    }

    fn read<T: Record>(&self) -> sqlx::Result<T> {
        match self {
            Self::Sqlite(row) => T::from_row(row),
            Self::Postgres(row) => T::from_row(row),
        }
    }
}

/// Connections to one database.
#[derive(Clone)]
pub enum Pool {
    Sqlite(SqlitePool),
    /// Connections that may only read.
    Postgres(PgPool),
    /// The connection that writes, always under [`WRITER_LOCK`].
    PostgresWriter(PgPool),
}

impl Pool {
    pub async fn begin(&self) -> sqlx::Result<Transaction> {
        Ok(Transaction(match self {
            Self::Sqlite(pool) => Conn::Sqlite(pool.begin().await?),
            Self::Postgres(pool) => Conn::Postgres(pool.begin().await?),
            Self::PostgresWriter(pool) => Conn::Postgres(pool.begin_with(BEGIN_WRITING).await?),
        }))
    }

    /// A connection for a few reads that belong together.
    pub async fn acquire(&self) -> sqlx::Result<Transaction> {
        self.begin().await
    }

    /// A transaction that sees one moment of the database throughout.
    pub async fn snapshot(&self) -> sqlx::Result<Transaction> {
        Ok(Transaction(match self {
            Self::Sqlite(pool) => Conn::Sqlite(pool.begin().await?),
            Self::Postgres(pool) | Self::PostgresWriter(pool) => {
                Conn::Postgres(pool.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").await?)
            }
        }))
    }

    pub async fn close(&self) {
        match self {
            Self::Sqlite(pool) => pool.close().await,
            Self::Postgres(pool) | Self::PostgresWriter(pool) => pool.close().await,
        }
    }

    pub fn is_postgres(&self) -> bool {
        !matches!(self, Self::Sqlite(_))
    }
}

/// The connection inside a transaction.
pub enum Conn {
    Sqlite(sqlx::Transaction<'static, Sqlite>),
    Postgres(sqlx::Transaction<'static, Postgres>),
}

impl Conn {
    pub fn is_postgres(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }
}

/// A transaction. Dropping it without committing takes its changes back.
pub struct Transaction(Conn);

impl Transaction {
    pub async fn rollback(self) -> sqlx::Result<()> {
        match self.0 {
            Conn::Sqlite(tx) => tx.rollback().await,
            Conn::Postgres(tx) => tx.rollback().await,
        }
    }

    pub async fn commit(self) -> sqlx::Result<()> {
        match self.0 {
            Conn::Sqlite(tx) => tx.commit().await,
            Conn::Postgres(tx) => tx.commit().await,
        }
    }
}

impl Deref for Transaction {
    type Target = Conn;

    fn deref(&self) -> &Conn {
        &self.0
    }
}

impl DerefMut for Transaction {
    fn deref_mut(&mut self) -> &mut Conn {
        &mut self.0
    }
}

pub enum Target<'a> {
    Pool(&'a Pool),
    Conn(&'a mut Conn),
}

/// Where a statement can run.
pub trait Executor<'a>: Send {
    fn target(self) -> Target<'a>;
}

impl<'a> Executor<'a> for &'a Pool {
    fn target(self) -> Target<'a> {
        Target::Pool(self)
    }
}

impl<'a> Executor<'a> for &'a mut Conn {
    fn target(self) -> Target<'a> {
        Target::Conn(self)
    }
}

impl<'a> Executor<'a> for &'a mut Transaction {
    fn target(self) -> Target<'a> {
        Target::Conn(self)
    }
}

/// What a statement changed.
#[derive(Debug, Clone, Copy)]
pub struct Done(u64);

impl Done {
    pub fn rows_affected(self) -> u64 {
        self.0
    }
}

/// Runs `$run` with `$query` built for whichever database `$target` is. A statement sent to
/// the PostgreSQL writer outside a transaction gets one of its own, to take the lock.
macro_rules! on {
    ($statement:expr, $target:expr, $query:ident, $executor:ident => $run:expr) => {{
        let Self { sql, mut args, .. } = $statement;
        args.checked()?;
        match $target.target() {
            Target::Pool(Pool::Sqlite(pool)) => {
                let $query = sqlx::query_with(sql.for_sqlite(), args.sqlite);
                let $executor = pool;
                $run.await?
            }
            Target::Pool(Pool::Postgres(pool)) => {
                let $query = sqlx::query_with(sql.for_postgres(), args.postgres);
                let $executor = pool;
                $run.await?
            }
            Target::Pool(Pool::PostgresWriter(pool)) => {
                let mut tx = pool.begin_with(BEGIN_WRITING).await?;
                let $query = sqlx::query_with(sql.for_postgres(), args.postgres);
                let $executor = &mut *tx;
                let found = $run.await?;
                tx.commit().await?;
                found
            }
            Target::Conn(Conn::Sqlite(tx)) => {
                let $query = sqlx::query_with(sql.for_sqlite(), args.sqlite);
                let $executor = &mut **tx;
                $run.await?
            }
            Target::Conn(Conn::Postgres(tx)) => {
                let $query = sqlx::query_with(sql.for_postgres(), args.postgres);
                let $executor = &mut **tx;
                $run.await?
            }
        }
    }};
}

/// A statement and the values bound to it.
pub struct Query {
    sql: Sql,
    args: Args,
}

pub fn query(sql: impl Into<Sql>) -> Query {
    Query { sql: sql.into(), args: Args::default() }
}

impl Query {
    pub fn bind<'t, T: Value<'t>>(mut self, value: T) -> Self {
        self.args.add(value);
        self
    }

    pub async fn execute<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Done> {
        Ok(Done(
            on!(self, executor, query, on => async { query.execute(on).await.map(|r| r.rows_affected()) }),
        ))
    }

    pub async fn fetch_all<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Vec<Row>> {
        Ok(on!(self, executor, query, on => async {
            query.fetch_all(on).await.map(|rows| rows.into_iter().map(Wrap::wrap).collect::<Vec<_>>())
        }))
    }

    pub async fn fetch_optional<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Option<Row>> {
        Ok(on!(self, executor, query, on => async {
            query.fetch_optional(on).await.map(|row| row.map(Wrap::wrap))
        }))
    }

    pub async fn fetch_one<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Row> {
        self.fetch_optional(executor).await?.ok_or(sqlx::Error::RowNotFound)
    }

    /// Rows one at a time, as they come.
    pub fn fetch<'a>(self, executor: impl Executor<'a>) -> BoxStream<'a, sqlx::Result<Row>> {
        let Self { sql, mut args } = self;
        if let Err(error) = args.checked() {
            return futures::stream::once(async { Err(error) }).boxed();
        }
        match executor.target() {
            Target::Pool(Pool::Sqlite(pool)) => {
                sqlx::query_with(sql.for_sqlite(), args.sqlite).fetch(pool).map_ok(Wrap::wrap).boxed()
            }
            Target::Pool(Pool::Postgres(pool) | Pool::PostgresWriter(pool)) => {
                sqlx::query_with(sql.for_postgres(), args.postgres).fetch(pool).map_ok(Wrap::wrap).boxed()
            }
            Target::Conn(Conn::Sqlite(tx)) => {
                sqlx::query_with(sql.for_sqlite(), args.sqlite).fetch(&mut **tx).map_ok(Wrap::wrap).boxed()
            }
            Target::Conn(Conn::Postgres(tx)) => sqlx::query_with(sql.for_postgres(), args.postgres)
                .fetch(&mut **tx)
                .map_ok(Wrap::wrap)
                .boxed(),
        }
    }
}

trait Wrap {
    fn wrap(self) -> Row;
}

impl Wrap for SqliteRow {
    fn wrap(self) -> Row {
        Row::Sqlite(self)
    }
}

impl Wrap for PgRow {
    fn wrap(self) -> Row {
        Row::Postgres(self)
    }
}

/// A statement whose rows are read as `T`.
pub struct QueryAs<T> {
    query: Query,
    row: PhantomData<fn() -> T>,
}

pub fn query_as<T: Record>(sql: impl Into<Sql>) -> QueryAs<T> {
    QueryAs { query: query(sql), row: PhantomData }
}

impl<T: Record> QueryAs<T> {
    pub fn bind<'t, V: Value<'t>>(mut self, value: V) -> Self {
        self.query.args.add(value);
        self
    }

    pub async fn fetch_all<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Vec<T>> {
        self.query.fetch_all(executor).await?.iter().map(Row::read).collect()
    }

    pub async fn fetch_optional<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Option<T>> {
        self.query.fetch_optional(executor).await?.as_ref().map(Row::read).transpose()
    }

    pub async fn fetch_one<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<T> {
        self.query.fetch_one(executor).await?.read()
    }

    pub fn fetch<'a>(self, executor: impl Executor<'a>) -> BoxStream<'a, sqlx::Result<T>>
    where
        T: 'a,
    {
        self.query.fetch(executor).map(|row| row.and_then(|row| row.read())).boxed()
    }
}

/// A statement whose rows are a single value.
pub struct QueryScalar<T>(QueryAs<(T,)>);

pub fn query_scalar<T>(sql: impl Into<Sql>) -> QueryScalar<T>
where
    (T,): Record,
{
    QueryScalar(query_as(sql))
}

impl<T> QueryScalar<T>
where
    (T,): Record,
{
    pub fn bind<'t, V: Value<'t>>(mut self, value: V) -> Self {
        self.0.query.args.add(value);
        self
    }

    pub async fn fetch_all<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Vec<T>> {
        Ok(self.0.fetch_all(executor).await?.into_iter().map(|row| row.0).collect())
    }

    pub async fn fetch_optional<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<Option<T>> {
        Ok(self.0.fetch_optional(executor).await?.map(|row| row.0))
    }

    pub async fn fetch_one<'a>(self, executor: impl Executor<'a>) -> sqlx::Result<T> {
        Ok(self.0.fetch_one(executor).await?.0)
    }
}

/// A statement put together piece by piece.
#[derive(Default)]
pub struct QueryBuilder {
    sqlite: String,
    postgres: String,
    args: Args,
}

impl QueryBuilder {
    pub fn new(sql: impl Display) -> Self {
        let mut builder = Self::default();
        builder.push(sql);
        builder
    }

    pub fn push(&mut self, sql: impl Display) -> &mut Self {
        let start = self.sqlite.len();
        let _ = write!(self.sqlite, "{sql}");
        self.postgres.push_str(&self.sqlite[start..]);
        self
    }

    /// Text that differs between the two. Both must hold the same number of placeholders.
    pub fn push_either(&mut self, sqlite: &str, postgres: &str) -> &mut Self {
        self.sqlite.push_str(sqlite);
        self.postgres.push_str(postgres);
        self
    }

    pub fn push_bind<'t, T: Value<'t>>(&mut self, value: T) -> &mut Self {
        self.args.add(value);
        self.push("?")
    }

    /// A value that each database takes in its own form.
    pub fn push_bind_either<'t, A, B>(&mut self, sqlite: A, postgres: B) -> &mut Self
    where
        A: Encode<'t, Sqlite> + Type<Sqlite>,
        B: Encode<'t, Postgres> + Type<Postgres>,
    {
        self.args.add_either(sqlite, postgres);
        self.push("?")
    }

    /// A value for the PostgreSQL text only, where SQLite's form needs none.
    pub fn push_bind_postgres<'t, B>(&mut self, value: B) -> &mut Self
    where
        B: Encode<'t, Postgres> + Type<Postgres>,
    {
        if let Err(error) = Arguments::add(&mut self.args.postgres, value) {
            self.args.failed.get_or_insert(error);
        }
        self.postgres.push('?');
        self
    }

    pub fn separated(&mut self, separator: &'static str) -> Separated<'_> {
        Separated { builder: self, separator, begun: false }
    }

    /// `VALUES (..), (..)`, one group for each item.
    pub fn push_values<I>(&mut self, items: I, mut row: impl FnMut(Separated<'_>, I::Item)) -> &mut Self
    where
        I: IntoIterator,
    {
        self.push("VALUES ");
        for (index, item) in items.into_iter().enumerate() {
            self.push(if index == 0 { "(" } else { ", (" });
            row(self.separated(", "), item);
            self.push(")");
        }
        self
    }

    pub fn build(&mut self) -> Query {
        let Self { sqlite, postgres, args } = std::mem::take(self);
        Query { sql: Sql { sqlite: Text::Built(sqlite), postgres: Some(Text::Built(postgres)) }, args }
    }

    pub fn build_query_as<T: Record>(&mut self) -> QueryAs<T> {
        QueryAs { query: self.build(), row: PhantomData }
    }

    pub fn build_query_scalar<T>(&mut self) -> QueryScalar<T>
    where
        (T,): Record,
    {
        QueryScalar(self.build_query_as())
    }
}

/// Pushes items with a separator between them.
pub struct Separated<'b> {
    builder: &'b mut QueryBuilder,
    separator: &'static str,
    begun: bool,
}

impl Separated<'_> {
    fn separate(&mut self) {
        if std::mem::replace(&mut self.begun, true) {
            self.builder.push(self.separator);
        }
    }

    pub fn push(&mut self, sql: impl Display) -> &mut Self {
        self.separate();
        self.builder.push(sql);
        self
    }

    pub fn push_bind<'t, T: Value<'t>>(&mut self, value: T) -> &mut Self {
        self.separate();
        self.builder.push_bind(value);
        self
    }

    pub fn push_unseparated(&mut self, sql: impl Display) -> &mut Self {
        self.builder.push(sql);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_numbered_and_quoted_text_is_left_alone() {
        assert_eq!(translate("a = ? AND b = ?"), "a = $1 AND b = $2");
        assert_eq!(translate("?2 OR x = ?1 OR ?2"), "$2 OR x = $1 OR $2");
        assert_eq!(
            translate("n LIKE 'why? LIKE %' AND m NOT LIKE ?"),
            "n ILIKE 'why? LIKE %' AND m NOT ILIKE $1"
        );
        assert_eq!(translate("-- is it? \nx = ?"), "-- is it? \nx = $1");
        assert_eq!(translate("LIKES likeness UNLIKE"), "LIKES likeness UNLIKE");
    }

    #[test]
    fn the_writer_lock_is_the_one_named() {
        assert!(BEGIN_WRITING.contains(&WRITER_LOCK.to_string()));
    }
}
