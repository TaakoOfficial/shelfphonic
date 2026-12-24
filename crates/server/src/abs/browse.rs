use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Reply, Shared, places, podcast_shape, podcasts, shape};
use crate::auth::Viewer;
use crate::catalog::items::{self, Group, GroupKind, Item, ItemProgress, ItemQuery, ItemSort, LibraryInfo};
use crate::error::{AppError, Result};
use crate::podcasts::apps;
use crate::progress;

const SHELF: i64 = 10;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Listing {
    pub(super) limit: Option<i64>,
    pub(super) page: Option<i64>,
    pub(super) sort: Option<String>,
    desc: Option<String>,
    pub(super) filter: Option<String>,
    collapseseries: Option<String>,
    include: Option<String>,
    pub(super) q: Option<String>,
    /// Of a podcast, when asking how far someone is in it.
    pub(super) episode: Option<String>,
}

fn is_on(flag: Option<&str>) -> bool {
    matches!(flag, Some("1" | "true"))
}

impl Listing {
    pub(super) fn descending(&self) -> bool {
        is_on(self.desc.as_deref())
    }
    /// None, like zero, asks for everything.
    fn limit(&self) -> Option<i64> {
        self.limit.filter(|l| *l > 0)
    }
    fn offset(&self) -> i64 {
        self.limit().unwrap_or(0).saturating_mul(self.page.unwrap_or(0).max(0))
    }
    pub(super) fn includes(&self, name: &str) -> bool {
        self.include.as_deref().is_some_and(|i| i.split(',').any(|part| part.trim() == name))
    }
    pub(super) fn page_of<T: Clone>(&self, all: &[T]) -> Vec<T> {
        let start = usize::try_from(self.offset()).unwrap_or(usize::MAX).min(all.len());
        let count = self.limit().and_then(|l| usize::try_from(l).ok()).unwrap_or(all.len());
        all[start..].iter().take(count).cloned().collect()
    }
    pub(super) fn answer(&self, results: Vec<Value>, total: i64) -> Value {
        json!({
            "results": results,
            "total": total,
            "limit": self.limit.unwrap_or(0),
            "page": self.page.unwrap_or(0),
            "sortBy": self.sort,
            "sortDesc": self.descending(),
            "filterBy": self.filter,
            "mediaType": "book",
            "minified": true,
            "collapseseries": is_on(self.collapseseries.as_deref()),
            "include": self.include.as_deref().unwrap_or(""),
            "offset": self.offset(),
        })
    }
}

/// Reads the value of a filter such as `authors.<base64>`. Some apps leave a `+` or a line
/// break unescaped in the address, where they arrive as spaces.
fn decode(value: &str) -> Option<String> {
    let value: String = value
        .trim_end()
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '='))
        .map(|c| match c {
            ' ' | '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    String::from_utf8(STANDARD_NO_PAD.decode(value).ok()?).ok()
}

/// Applies an app's filter. False means that nothing can match, which is also the answer
/// to a filter this server doesn't know: showing every book instead would mislead.
fn apply_filter<'a>(query: &mut ItemQuery<'a>, group: &str, value: &'a str) -> bool {
    match (group, value) {
        ("all", _) => {}
        ("authors", id) => query.author = Some(id),
        ("series", "no-series") => query.without_series = true,
        ("series", id) => query.series = Some(id),
        ("narrators", name) => query.narrator_name = Some(name),
        ("genres", name) => query.genre_name = Some(name),
        ("languages", language) => query.language = Some(language),
        ("progress", "finished") => query.progress = Some(ItemProgress::Finished),
        ("progress", "not-finished") => query.progress = Some(ItemProgress::NotFinished),
        ("progress", "not-started") => query.progress = Some(ItemProgress::NotStarted),
        ("progress", "in-progress") => query.progress = Some(ItemProgress::InProgress),
        ("ebooks", "ebook") => query.has_ebook = Some(true),
        ("ebooks", "no-ebook") => query.has_ebook = Some(false),
        ("issues", _) => query.missing = Some(true),
        _ => return false,
    }
    true
}

fn sort(name: Option<&str>) -> ItemSort {
    match name.unwrap_or_default() {
        "media.metadata.authorName" | "media.metadata.authorNameLF" => ItemSort::Author,
        "media.metadata.publishedYear" => ItemSort::Year,
        "addedAt" | "birthtimeMs" => ItemSort::Added,
        "updatedAt" | "mtimeMs" => ItemSort::Updated,
        "size" => ItemSort::Size,
        "media.duration" => ItemSort::Duration,
        "sequence" => ItemSort::Sequence,
        "progress" | "progress.createdAt" => ItemSort::Listened,
        "progress.finishedAt" => ItemSort::Finished,
        "random" => ItemSort::Random,
        _ => ItemSort::Title,
    }
}

pub(super) async fn visible(app: &Shared, viewer: &Viewer, id: &str) -> Result<(usize, LibraryInfo)> {
    items::libraries(&app.db.read, viewer)
        .await?
        .into_iter()
        .enumerate()
        .find(|(_, l)| l.id == id)
        .ok_or_else(|| AppError::not_found("library_not_found", "That library does not exist."))
}

pub async fn libraries(State(app): State<Shared>, viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    let mut out = Vec::new();
    for (order, library) in items::libraries(&app.db.read, &viewer).await?.iter().enumerate() {
        let mut value = shape::library(library, order);
        if query.includes("stats") {
            let totals = items::totals(&app.db.read, &viewer, &library.id).await?;
            value["stats"] = json!({
                "totalItems": totals.items,
                "totalSize": totals.size,
                "totalDuration": shape::seconds(totals.duration_ms),
                "numAudioFiles": totals.audio_files,
            });
        }
        out.push(value);
    }
    out.extend(podcasts::entry(&app, out.len(), query.includes("stats")).await?);
    Ok(Json(json!({ "libraries": out })))
}

fn refs(groups: &[Group]) -> Vec<Value> {
    groups.iter().map(|g| json!({ "id": g.id, "name": g.name })).collect()
}

fn names(groups: &[Group]) -> Vec<&str> {
    groups.iter().map(|g| g.name.as_str()).collect()
}

pub async fn library(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    let (order, library) = visible(&app, &viewer, &id).await?;
    let library = shape::library(&library, order);
    if !query.includes("filterdata") {
        return Ok(Json(library));
    }
    let filters = filters(&app, &viewer, &id).await?;
    Ok(Json(json!({
        "library": library,
        "issues": filters["numIssues"],
        "numUserPlaylists": 0,
        "filterdata": filters,
    })))
}

pub async fn filterdata(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    visible(&app, &viewer, &id).await?;
    Ok(Json(filters(&app, &viewer, &id).await?))
}

/// Everything a library can be filtered by.
async fn filters(app: &Shared, viewer: &Viewer, id: &str) -> Result<Value> {
    let groups = |kind| items::groups(&app.db.read, viewer, kind, Some(id), None);
    let (authors, narrators, series, genres, languages, totals) = tokio::try_join!(
        groups(GroupKind::Author),
        groups(GroupKind::Narrator),
        groups(GroupKind::Series),
        groups(GroupKind::Genre),
        items::languages(&app.db.read, viewer, id),
        items::totals(&app.db.read, viewer, id),
    )?;
    Ok(json!({
        "authors": refs(&authors),
        "series": refs(&series),
        "narrators": names(&narrators),
        "genres": names(&genres),
        "languages": languages,
        "tags": [],
        "publishers": [],
        "publishedDecades": [],
        "bookCount": totals.items,
        "authorCount": authors.len(),
        "seriesCount": series.len(),
        "podcastCount": 0,
        "numIssues": totals.missing,
    }))
}

pub async fn items(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    visible(&app, &viewer, &id).await?;
    let filter = query.filter.as_deref().filter(|f| !f.is_empty());
    let (group, value) = filter.unwrap_or("all").split_once('.').unwrap_or((filter.unwrap_or("all"), ""));
    let value = decode(value);
    let mut wanted = ItemQuery {
        library: Some(&id),
        sort: sort(query.sort.as_deref()),
        descending: query.descending(),
        collapse_series: is_on(query.collapseseries.as_deref()),
        limit: query.limit(),
        offset: query.offset(),
        ..Default::default()
    };
    let possible = value.as_deref().is_some_and(|value| apply_filter(&mut wanted, group, value));
    if !possible {
        return Ok(Json(query.answer(vec![], 0)));
    }
    if wanted.sort == ItemSort::Sequence && wanted.series.is_none() {
        wanted.sort = ItemSort::Title;
    }
    // Collapsing the one series on show would leave a single entry.
    wanted.collapse_series &= wanted.series.is_none();
    let page = items::list(&app.db.read, &viewer, &wanted).await?;
    let results = page
        .items
        .iter()
        .map(|(item, collapsed)| match wanted.series {
            Some(series) => shape::in_series(item, series),
            None => shape::collapsed(item, collapsed.as_ref()),
        })
        .collect();
    Ok(Json(query.answer(results, page.total)))
}

/// Series with the books in them, in reading order.
async fn with_books(app: &Shared, viewer: &Viewer, groups: &[Group], library: &str) -> Result<Vec<Value>> {
    let ids: Vec<&str> = groups.iter().map(|g| g.id.as_str()).collect();
    let members = items::series_members(&app.db.read, viewer, &ids).await?;
    let wanted: Vec<String> = members.iter().map(|m| m.1.clone()).collect();
    let books: HashMap<String, Value> = items::load(&app.db.read, viewer, &wanted)
        .await?
        .iter()
        .map(|item| (item.id.clone(), shape::listed(item)))
        .collect();
    let mut by_series: HashMap<&str, Vec<&Value>> = HashMap::new();
    for (series, item) in &members {
        if let Some(book) = books.get(item) {
            by_series.entry(series).or_default().push(book);
        }
    }
    Ok(groups
        .iter()
        .map(|group| {
            let mut value = shape::series(group, library);
            value["books"] = json!(by_series.get(group.id.as_str()).cloned().unwrap_or_default());
            value
        })
        .collect())
}

/// Orders groups the way apps ask for them. They arrive sorted by name.
fn order_groups(groups: &mut [Group], query: &Listing) {
    match query.sort.as_deref() {
        Some("numBooks") => groups.sort_by_key(|g| g.work_count),
        Some("addedAt") => groups.sort_by_key(|g| g.added_at),
        Some("lastBookUpdated" | "updatedAt") => groups.sort_by_key(|g| g.updated_at),
        _ => {}
    }
    if query.descending() {
        groups.reverse();
    }
}

pub async fn series_list(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    visible(&app, &viewer, &id).await?;
    let mut all = items::groups(&app.db.read, &viewer, GroupKind::Series, Some(&id), None).await?;
    order_groups(&mut all, &query);
    let results = with_books(&app, &viewer, &query.page_of(&all), &id).await?;
    Ok(Json(query.answer(results, all.len() as i64)))
}

async fn group(app: &Shared, viewer: &Viewer, kind: GroupKind, id: &str) -> Result<Group> {
    items::groups(&app.db.read, viewer, kind, None, Some(id))
        .await?
        .pop()
        .ok_or_else(|| AppError::not_found("group_not_found", "That does not exist."))
}

pub async fn series(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    let found = group(&app, &viewer, GroupKind::Series, &id).await?;
    let members = items::series_members(&app.db.read, &viewer, &[&id]).await?;
    let ids: Vec<String> = members.into_iter().map(|m| m.1).collect();
    let first = items::load(&app.db.read, &viewer, ids.get(..1).unwrap_or_default()).await?;
    let mut value = shape::series(&found, first.first().map_or("", |i| i.library_id.as_str()));
    if query.includes("progress") {
        let finished: Vec<String> = progress::entries(&app.db, &viewer, None)
            .await?
            .into_iter()
            .filter(|p| p.finished && ids.contains(&p.edition_id))
            .map(|p| p.edition_id)
            .collect();
        value["progress"] = json!({
            "isFinished": finished.len() == ids.len(),
            "libraryItemIds": ids,
            "libraryItemIdsFinished": finished,
        });
    }
    value["rssFeed"] = Value::Null;
    Ok(Json(value))
}

pub async fn authors(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    visible(&app, &viewer, &id).await?;
    let mut all = items::groups(&app.db.read, &viewer, GroupKind::Author, Some(&id), None).await?;
    order_groups(&mut all, &query);
    let shown: Vec<Value> = query.page_of(&all).iter().map(|a| shape::author(a, &id)).collect();
    // Without a page, apps expect the list under another name.
    if query.limit.is_none() && query.page.is_none() {
        return Ok(Json(json!({ "authors": shown })));
    }
    Ok(Json(query.answer(shown, all.len() as i64)))
}

pub async fn author(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    let found = group(&app, &viewer, GroupKind::Author, &id).await?;
    let books =
        items::list(&app.db.read, &viewer, &ItemQuery { author: Some(&id), ..Default::default() }).await?;
    let books: Vec<Item> = books.items.into_iter().map(|(item, _)| item).collect();
    let mut value = shape::author(&found, books.first().map_or("", |i| i.library_id.as_str()));
    if query.includes("items") {
        value["libraryItems"] = books.iter().map(shape::listed).collect();
        if query.includes("series") {
            let mut series: Vec<(&str, &str, Vec<Value>)> = Vec::new();
            for book in &books {
                for one in &book.series {
                    let listed = shape::in_series(book, &one.id);
                    match series.iter_mut().find(|s| s.0 == one.id) {
                        Some(known) => known.2.push(listed),
                        None => series.push((&one.id, &one.name, vec![listed])),
                    }
                }
            }
            value["series"] = series
                .into_iter()
                .map(|(id, name, items)| json!({ "id": id, "name": name, "items": items }))
                .collect();
        }
    }
    Ok(Json(value))
}

pub async fn narrators(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    visible(&app, &viewer, &id).await?;
    let all = items::groups(&app.db.read, &viewer, GroupKind::Narrator, Some(&id), None).await?;
    let all: Vec<Value> =
        all.iter().map(|n| json!({ "id": n.id, "name": n.name, "numBooks": n.work_count })).collect();
    Ok(Json(json!({ "narrators": all })))
}

/// The home page: only shelves with something on them.
pub async fn personalized(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    visible(&app, &viewer, &id).await?;
    let shelf = async |key: &str, label: &str, text: &str, query: ItemQuery<'_>| -> Result<Option<Value>> {
        let page = items::list(
            &app.db.read,
            &viewer,
            &ItemQuery { library: Some(&id), descending: true, limit: Some(SHELF), ..query },
        )
        .await?;
        Ok((page.total > 0).then(|| {
            json!({
                "id": key,
                "label": text,
                "labelStringKey": label,
                "type": "book",
                "entities": page.items.iter().map(|(item, _)| shape::listed(item)).collect::<Vec<_>>(),
                "total": page.total,
            })
        }))
    };
    let of = |progress, sort| ItemQuery { progress, sort, ..Default::default() };
    let shelves = [
        shelf(
            "continue-listening",
            "LabelContinueListening",
            "Continue Listening",
            of(Some(ItemProgress::InProgress), ItemSort::Listened),
        )
        .await?,
        shelf("recently-added", "LabelRecentlyAdded", "Recently Added", of(None, ItemSort::Added)).await?,
        shelf(
            "listen-again",
            "LabelListenAgain",
            "Listen Again",
            of(Some(ItemProgress::Finished), ItemSort::Finished),
        )
        .await?,
    ];
    Ok(Json(shelves.into_iter().flatten().collect()))
}

pub async fn search(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    visible(&app, &viewer, &id).await?;
    let limit = query.limit().unwrap_or(12).min(100);
    let words = query.q.as_deref().unwrap_or_default().trim().to_lowercase();
    let books = ItemQuery {
        library: Some(&id),
        q: Some(&words),
        sort: ItemSort::Relevance,
        limit: Some(limit),
        ..Default::default()
    };
    let named = async |kind| -> Result<Vec<Group>> {
        if words.is_empty() {
            return Ok(vec![]);
        }
        let mut found = items::groups(&app.db.read, &viewer, kind, Some(&id), None).await?;
        found.retain(|g| g.name.to_lowercase().contains(&words));
        found.truncate(usize::try_from(limit).unwrap_or(12));
        Ok(found)
    };
    let (books, series, authors, narrators, genres) = tokio::try_join!(
        items::list(&app.db.read, &viewer, &books),
        named(GroupKind::Series),
        named(GroupKind::Author),
        named(GroupKind::Narrator),
        named(GroupKind::Genre),
    )?;
    let series: Vec<Value> = with_books(&app, &viewer, &series, &id)
        .await?
        .into_iter()
        .map(|mut series| {
            let books = series["books"].take();
            json!({ "series": series, "books": books })
        })
        .collect();
    let counted = |groups: &[Group]| -> Vec<Value> {
        groups
            .iter()
            .map(|g| json!({ "name": g.name, "numItems": g.work_count, "numBooks": g.work_count }))
            .collect()
    };
    Ok(Json(json!({
        "book": books.items.iter().map(|(b, _)| json!({ "libraryItem": shape::found(b) })).collect::<Vec<_>>(),
        "podcast": [],
        "series": series,
        "authors": authors.iter().map(|a| shape::author(a, &id)).collect::<Vec<_>>(),
        "narrators": counted(&narrators),
        "genres": counted(&genres),
        "tags": [],
    })))
}

pub async fn stats(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    visible(&app, &viewer, &id).await?;
    let top = async |sort| {
        let query = ItemQuery {
            library: Some(&id),
            sort,
            descending: true,
            limit: Some(SHELF),
            ..Default::default()
        };
        items::list(&app.db.read, &viewer, &query).await
    };
    let groups = |kind| items::groups(&app.db.read, &viewer, kind, Some(&id), None);
    let (totals, largest, longest, mut authors, mut genres) = tokio::try_join!(
        items::totals(&app.db.read, &viewer, &id),
        top(ItemSort::Size),
        top(ItemSort::Duration),
        groups(GroupKind::Author),
        groups(GroupKind::Genre),
    )?;
    let (author_count, genre_count) = (authors.len(), genres.len());
    for groups in [&mut authors, &mut genres] {
        groups.sort_by_key(|g| std::cmp::Reverse(g.work_count));
    }
    authors.truncate(10);
    Ok(Json(json!({
        "totalItems": totals.items,
        "totalAuthors": author_count,
        "totalGenres": genre_count,
        "totalSize": totals.size,
        "totalDuration": shape::seconds(totals.duration_ms),
        "numAudioTracks": totals.audio_files,
        "largestItems": largest.items.iter()
            .map(|(i, _)| json!({ "id": i.id, "title": i.title, "size": i.size })).collect::<Vec<_>>(),
        "longestItems": longest.items.iter()
            .map(|(i, _)| json!({ "id": i.id, "title": i.title, "duration": shape::seconds(i.duration_ms) }))
            .collect::<Vec<_>>(),
        "authorsWithCount": authors.iter()
            .map(|a| json!({ "id": a.id, "name": a.name, "count": a.work_count })).collect::<Vec<_>>(),
        "genresWithCount": genres.iter()
            .map(|g| json!({ "genre": g.name, "count": g.work_count })).collect::<Vec<_>>(),
    })))
}

pub async fn item(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    if let Some(podcast) = podcasts::item(&app, &viewer, &id, &query).await? {
        return Ok(Json(podcast));
    }
    let item = items::get(&app.db.read, &viewer, &id).await?;
    let mut value = shape::full(&item, &items::contents(&app.db.read, &item).await?);
    if query.includes("progress") {
        value["userMediaProgress"] = json!(places::books(&app, &viewer, Some(&id)).await?.pop());
    }
    value["rssFeed"] = Value::Null;
    Ok(Json(value))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    library_item_ids: Vec<String>,
}

pub async fn batch(State(app): State<Shared>, viewer: Viewer, Json(body): Json<Batch>) -> Reply {
    let wanted = &body.library_item_ids[..body.library_item_ids.len().min(500)];
    let mut out = Vec::new();
    for item in items::load(&app.db.read, &viewer, wanted).await? {
        out.push(shape::full(&item, &items::contents(&app.db.read, &item).await?));
    }
    // What is left may be podcasts. Their episodes are asked for one podcast at a time.
    let others: Vec<&str> = wanted.iter().map(String::as_str).collect();
    let shows = apps::shows(&app.db, Some(&others)).await?;
    out.extend(shows.iter().map(podcast_shape::listed));
    Ok(Json(json!({ "libraryItems": out })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_survive_careless_encoding() {
        assert_eq!(decode("Um9iIEluZ2xpcw==").as_deref(), Some("Rob Inglis"));
        assert_eq!(decode("Um9iIEluZ2xpcw").as_deref(), Some("Rob Inglis"));
        assert_eq!(decode("Um9iIEluZ2xpcw==\n").as_deref(), Some("Rob Inglis"));
        // "+" turned into a space on the way.
        assert_eq!(decode("fn5  w==").as_deref(), decode("fn5++w==").as_deref());
        assert_eq!(decode("%%%"), None);
    }

    #[test]
    fn an_unknown_filter_matches_nothing() {
        let mut query = ItemQuery::default();
        assert!(!apply_filter(&mut query, "tags", "x"));
        assert!(!apply_filter(&mut query, "progress", "audio-in-progress"));
        assert!(apply_filter(&mut query, "all", ""));
    }
}
