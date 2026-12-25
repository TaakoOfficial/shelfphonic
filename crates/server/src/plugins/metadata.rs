//! A plugin as a place to look up the details of a book. What it offers is compared and
//! applied by a person, through the ordinary edit.

use serde::{Deserialize, Serialize};
use serde_json::json;
use shelfphonic_media::cover::MAX_SOURCE_BYTES;
use shelfphonic_media::text::html_to_text;
use utoipa::ToSchema;

use super::{CALL_WITHIN, Permission, Plugins, tidy};
use crate::error::{AppError, Result};

const RESULTS: usize = 8;
const MAX_MATCH_ID: usize = 200;
const MAX_COVER: usize = MAX_SOURCE_BYTES as usize / 2;

#[derive(Serialize, ToSchema)]
pub struct MetadataSource {
    pub id: String,
    pub name: String,
}

/// One book a plugin says might be the one searched for.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PluginMatch {
    /// How the plugin names it.
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    pub published_year: Option<i64>,
    #[serde(default)]
    pub genres: Vec<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub has_cover: bool,
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    matches: Vec<PluginMatch>,
}

fn is_match_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_MATCH_ID && !id.chars().any(char::is_control)
}

fn read(found: PluginMatch) -> Option<PluginMatch> {
    let lines = |values: Vec<String>, most| values.iter().filter_map(|v| tidy(v, most)).take(20).collect();
    Some(PluginMatch {
        title: tidy(&found.title, 500)?,
        subtitle: found.subtitle.as_deref().and_then(|v| tidy(v, 500)),
        authors: lines(found.authors, 200),
        published_year: found.published_year.filter(|y| (-4000..=2200).contains(y)),
        genres: lines(found.genres, 40),
        description: found
            .description
            .filter(|d| d.len() <= 50_000)
            .and_then(|d| html_to_text(&d.replace("\r\n", "\n"))),
        has_cover: found.has_cover,
        id: Some(found.id).filter(|id| is_match_id(id))?,
    })
}

pub async fn providers(plugins: &Plugins) -> Result<Vec<MetadataSource>> {
    Ok(plugins
        .holding(Permission::MetadataSearch)
        .await?
        .into_iter()
        .map(|(id, manifest)| MetadataSource { id, name: manifest.name })
        .collect())
}

pub async fn search(
    plugins: &Plugins,
    id: &str,
    title: &str,
    author: Option<&str>,
) -> Result<Vec<PluginMatch>> {
    let input = json!({ "title": title, "author": author });
    let found: Found = plugins.call(id, "metadata.search", Permission::MetadataSearch, input).await?;
    Ok(found.matches.into_iter().filter_map(read).take(RESULTS).collect())
}

/// The picture a plugin has for a match, as it sent it: still to be decoded and checked.
pub async fn cover(plugins: &Plugins, id: &str, match_id: &str) -> Result<Vec<u8>> {
    if !is_match_id(match_id) {
        return Err(AppError::not_found("match_not_found", "That is not a match."));
    }
    plugins
        .call_for_file(
            id,
            "metadata.cover",
            Permission::MetadataSearch,
            json!({ "match_id": match_id }),
            MAX_COVER,
            CALL_WITHIN,
        )
        .await
}
