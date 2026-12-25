//! A plugin as a source of books: the same [`ContentProvider`] as the built-in sources, so
//! that the queue, limits, placing of files and permission checks are the ones already there.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use shelfphonic_storage::{Fetched, Url};

use super::manifest::Manifest;
use super::{Permission, Plugins, tidy};
use crate::content::{
    About, ContentItem, ContentKind, ContentProvider, ContentResults, Failure, FileKind, PAGE, Plan,
    PlanFile, SearchBy, file_name,
};
use crate::error::{AppError, Result};

/// Before a plugin's id wherever a source is named.
const PREFIX: &str = "plugin:";
const DAILY_LIMIT: i64 = 100;
const MAX_ITEM_ID: usize = 200;
const MAX_REF: usize = 500;
const MAX_FILES: usize = 500;

struct Source {
    plugins: Arc<Plugins>,
    id: String,
    contents: ContentKind,
    about: About,
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    title: String,
    #[serde(default)]
    authors: Vec<String>,
    language: Option<String>,
    detail: Option<String>,
    page_url: Option<String>,
}

#[derive(Deserialize)]
struct Planned {
    title: String,
    #[serde(default)]
    authors: Vec<String>,
    files: Vec<PlannedFile>,
}

#[derive(Deserialize)]
struct PlannedFile {
    name: String,
    kind: String,
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default)]
    optional: bool,
}

fn plain(value: &str, most: usize) -> bool {
    !value.is_empty() && value.len() <= most && !value.chars().any(char::is_control)
}

fn people(names: &[String]) -> Vec<String> {
    names.iter().filter_map(|n| tidy(n, 200)).take(20).collect()
}

/// Turns what a plugin planned into files with safe names, each a kind that belongs there.
fn files(contents: ContentKind, planned: Vec<PlannedFile>) -> Option<Vec<PlanFile>> {
    if planned.len() > MAX_FILES {
        return None;
    }
    let mut taken = HashSet::new();
    let mut found = Vec::new();
    for file in planned {
        let (kind, ending) = match (file.kind.as_str(), contents) {
            ("epub", ContentKind::Ebooks) => (FileKind::Epub, "epub"),
            ("mp3", ContentKind::Audiobooks) => (FileKind::Mp3, "mp3"),
            ("jpeg", _) => (FileKind::Jpeg, "jpg"),
            _ => return None,
        };
        if !plain(&file.reference, MAX_REF) {
            return None;
        }
        // The ending is ours, so a plugin can't place a record or a list beside the book.
        let stem = file.name.rsplit_once('.').map_or(file.name.as_str(), |(stem, _)| stem);
        let stem = file_name(stem, 120);
        let mut name = format!("{stem}.{ending}");
        let mut number = 1;
        while !taken.insert(name.to_lowercase()) {
            number += 1;
            name = format!("{stem} {number}.{ending}");
        }
        let url = Url::parse_with_params("plugin:file", [("ref", &file.reference)]).ok()?;
        // A book without its cover is still a book; one without its words or sound is not.
        let optional = file.optional && kind == FileKind::Jpeg;
        found.push(PlanFile { name, urls: vec![url], kind, optional });
    }
    found.iter().any(|f| f.kind != FileKind::Jpeg).then_some(found)
}

impl Source {
    fn new(plugins: &Arc<Plugins>, id: String, manifest: Manifest) -> Option<Self> {
        let contents = manifest.content.as_ref()?.contents;
        let about = About {
            id: Cow::Owned(format!("{PREFIX}{id}")),
            name: Cow::Owned(manifest.name),
            kind: contents,
            note: Cow::Owned(manifest.description),
            search_by: &[SearchBy::Any],
            daily_limit: DAILY_LIMIT,
        };
        Some(Self { plugins: plugins.clone(), id, contents, about })
    }

    fn unusable(&self) -> Failure {
        Failure::Plugin(format!("{} sent an answer that can't be used.", self.about.name))
    }

    async fn ask<T: serde::de::DeserializeOwned>(
        &self,
        operation: &str,
        input: serde_json::Value,
    ) -> Result<T, Failure> {
        self.plugins
            .call(&self.id, operation, Permission::ContentSearch, input)
            .await
            .map_err(|error| Failure::Plugin(error.to_string()))
    }
}

#[async_trait]
impl ContentProvider for Source {
    fn about(&self) -> &About {
        &self.about
    }

    async fn search(&self, query: &str, _: SearchBy, page: u32) -> Result<ContentResults, Failure> {
        let found: Found = self.ask("content.search", json!({ "query": query, "page": page })).await?;
        let items = found
            .items
            .into_iter()
            .filter(|item| plain(&item.id, MAX_ITEM_ID))
            .filter_map(|item| {
                Some(ContentItem {
                    title: tidy(&item.title, 300)?,
                    authors: people(&item.authors),
                    language: item.language.as_deref().and_then(|v| tidy(v, 40)),
                    detail: item.detail.as_deref().and_then(|v| tidy(v, 300)),
                    // A link a person will follow, so nothing but a web page.
                    page_url: item.page_url.filter(|u| {
                        u.len() <= 500 && Url::parse(u).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                    }),
                    id: item.id,
                })
            })
            .take(PAGE)
            .collect();
        Ok(ContentResults { items, has_more: found.has_more })
    }

    async fn plan(&self, id: &str) -> Result<Plan, Failure> {
        if !plain(id, MAX_ITEM_ID) {
            return Err(self.unusable());
        }
        let planned: Planned = self.ask("content.plan", json!({ "item_id": id })).await?;
        let title = tidy(&planned.title, 300).ok_or_else(|| self.unusable())?;
        let files = files(self.contents, planned.files).ok_or_else(|| self.unusable())?;
        Ok(Plan { title, authors: people(&planned.authors), files })
    }

    async fn file(&self, url: &Url) -> Result<Fetched, Failure> {
        let reference = url
            .query_pairs()
            .find(|(key, _)| key == "ref")
            .map(|(_, value)| value.into_owned())
            .ok_or_else(|| self.unusable())?;
        self.plugins
            .open(&self.id, "content.file", Permission::ContentSearch, json!({ "ref": reference }))
            .await
            .map_err(|error| Failure::Plugin(error.to_string()))?
            .map_err(|error| Failure::Plugin(error.message))
    }
}

impl Plugins {
    /// The sources that plugins offer and that are ready.
    pub async fn content_sources(self: &Arc<Self>) -> Result<Vec<Arc<dyn ContentProvider>>> {
        Ok(self
            .holding(Permission::ContentSearch)
            .await?
            .into_iter()
            .filter_map(|(id, manifest)| Source::new(self, id, manifest))
            .map(|source| Arc::new(source) as Arc<dyn ContentProvider>)
            .collect())
    }

    /// One of them, by the name it has among sources.
    pub async fn content_source(self: &Arc<Self>, name: &str) -> Result<Arc<dyn ContentProvider>> {
        self.content_sources()
            .await?
            .into_iter()
            .find(|source| source.about().id == name)
            .ok_or_else(|| AppError::not_found("source_not_found", "There is no such source."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(name: &str, kind: &str) -> PlannedFile {
        PlannedFile { name: name.into(), kind: kind.into(), reference: "r".into(), optional: true }
    }

    #[test]
    fn a_plan_names_only_safe_files_of_its_own_kind() {
        let found = files(
            ContentKind::Ebooks,
            vec![planned("../../Book.opf", "epub"), planned("Book", "epub"), planned("c.jpg", "jpeg")],
        )
        .unwrap();
        let names: Vec<&str> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Book.epub", "Book 2.epub", "c.jpg"]);
        assert!(!found[0].optional && found[2].optional);
        for wrong in [vec![planned("a", "mp3")], vec![planned("a", "exe")], vec![planned("c", "jpeg")]] {
            assert!(files(ContentKind::Ebooks, wrong).is_none());
        }
    }
}
