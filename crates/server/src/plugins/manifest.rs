//! What a plugin says about itself, and the rules for believing it. Everything here is
//! judged before an administrator is shown it.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use crate::content::ContentKind;
use crate::error::{AppError, Result};

/// The form of the manifest this server reads.
const MANIFEST: u32 = 1;
/// The versions of the call protocol this server speaks.
pub const PROTOCOLS: [u32; 1] = [1];

const MAX_SETTINGS: usize = 20;
const MAX_OPTIONS: usize = 20;
const MAX_VALUE: usize = 2000;
const MIN_EVERY: u32 = 15;
const MAX_EVERY: u32 = 7 * 24 * 60;

/// One thing a plugin may be given or allowed to do. Nothing else is possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema)]
pub enum Permission {
    #[serde(rename = "metadata.search")]
    MetadataSearch,
    /// Being asked about many books in one go, which tells it far more than one search does.
    #[serde(rename = "metadata.match_many")]
    MetadataMatchMany,
    #[serde(rename = "storage.read")]
    StorageRead,
    #[serde(rename = "content.search")]
    ContentSearch,
    #[serde(rename = "events.books.added")]
    BooksAdded,
    #[serde(rename = "events.scan.finished")]
    ScanFinished,
    #[serde(rename = "events.request.created")]
    RequestCreated,
    #[serde(rename = "events.request.answered")]
    RequestAnswered,
    #[serde(rename = "events.backup.failed")]
    BackupFailed,
    #[serde(rename = "libraries.read")]
    LibrariesRead,
    #[serde(rename = "libraries.scan")]
    LibrariesScan,
    #[serde(rename = "podcasts.refresh")]
    PodcastsRefresh,
    #[serde(rename = "backups.create")]
    BackupsCreate,
    #[serde(rename = "catalog.read")]
    CatalogRead,
    #[serde(rename = "files.import")]
    FilesImport,
}

impl Permission {
    /// The permission to be told of an event, by its webhook name.
    pub fn of_event(name: &str) -> Option<Self> {
        match name {
            "books.added" => Some(Self::BooksAdded),
            "scan.finished" => Some(Self::ScanFinished),
            "request.created" => Some(Self::RequestCreated),
            "request.answered" => Some(Self::RequestAnswered),
            "backup.failed" => Some(Self::BackupFailed),
            _ => None,
        }
    }

    /// Something a plugin may ask the server to do.
    pub fn is_action(self) -> bool {
        matches!(self, Self::LibrariesScan | Self::PodcastsRefresh | Self::BackupsCreate)
    }

    fn is_event(self) -> bool {
        matches!(
            self,
            Self::BooksAdded
                | Self::ScanFinished
                | Self::RequestCreated
                | Self::RequestAnswered
                | Self::BackupFailed
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Metadata,
    Content,
    Notifications,
    Automation,
    Export,
    Import,
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum SettingType {
    Text,
    /// Stored encrypted, and never shown again.
    Secret,
    Number,
    Boolean,
    Choice,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Setting {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: SettingType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub help: Option<String>,
    /// What applies until something else is chosen. Never for a secret.
    #[serde(default)]
    pub default: Option<Value>,
    /// What a `choice` can be.
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentAbout {
    pub contents: ContentKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportAbout {
    /// The name the exported file is saved under.
    pub file_name: String,
}

/// A plugin's description of itself. Fields this server does not know are ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest: u32,
    /// Names the plugin across its versions, such as `org.example.shelf`.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub protocols: Vec<u32>,
    pub kinds: Vec<Kind>,
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// How often an automation is run without anything having happened.
    #[serde(default)]
    pub every_minutes: Option<u32>,
    #[serde(default)]
    pub content: Option<ContentAbout>,
    #[serde(default)]
    pub export: Option<ExportAbout>,
}

fn refuse(why: impl Into<String>) -> AppError {
    AppError::invalid("invalid_manifest", format!("The plugin's description can't be used: {}", why.into()))
}

fn one_line(value: &str, most: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= most && !value.chars().any(char::is_control)
}

/// Whether a name is safe as part of a folder name, as a content plugin's name becomes.
fn safe_name(value: &str) -> bool {
    one_line(value, 60)
        && value.trim() == value
        && !value.starts_with('.')
        && !value.ends_with('.')
        && !value.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
}

fn safe_file_name(value: &str) -> bool {
    value.len() <= 64
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        && !value.ends_with(['.', ' '])
        // Saved on the administrator's machine, so only kinds of file that are read, not run.
        && value
            .rsplit_once('.')
            .is_some_and(|(_, kind)| EXPORTED.iter().any(|e| kind.eq_ignore_ascii_case(e)))
}

const EXPORTED: &[&str] = &["csv", "tsv", "json", "txt", "xml", "opml"];

impl Manifest {
    /// Reads and checks a manifest as it arrived.
    pub fn read(body: &[u8]) -> Result<Self> {
        let value: Value =
            serde_json::from_slice(body).map_err(|_| refuse("it is not a JSON description."))?;
        // Judged first: a later form may not read as this one at all.
        match value.get("manifest").and_then(Value::as_u64) {
            Some(found) if found == u64::from(MANIFEST) => {}
            Some(found) => {
                return Err(AppError::invalid(
                    "incompatible_plugin",
                    format!("This plugin uses manifest version {found}. This server reads version 1."),
                ));
            }
            None => return Err(refuse("it has no manifest version.")),
        }
        let manifest: Self = serde_json::from_value(value).map_err(|error| refuse(format!("{error}.")))?;
        manifest.check()?;
        Ok(manifest)
    }

    /// Whether this server speaks a protocol version the plugin does.
    pub fn compatible(&self) -> bool {
        self.protocols.iter().any(|version| PROTOCOLS.contains(version))
    }

    fn check(&self) -> Result<()> {
        if !self.compatible() {
            return Err(AppError::invalid(
                "incompatible_plugin",
                "This plugin speaks none of the protocol versions this server does (version 1).",
            ));
        }
        let id_ok = (3..=64).contains(&self.id.len())
            && self.id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
        if !id_ok {
            return Err(refuse("the id must be 3 to 64 lower-case letters, digits, dots and dashes."));
        }
        if !safe_name(&self.name) {
            return Err(refuse("the name must be up to 60 characters, without / \\ : * ? \" < > |."));
        }
        let version_ok = !self.version.is_empty()
            && self.version.len() <= 32
            && self.version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'));
        if !version_ok {
            return Err(refuse("the version must be like 1.2.0."));
        }
        if self.description.chars().count() > 500 {
            return Err(refuse("the description is longer than 500 characters."));
        }
        self.check_permissions()?;
        self.check_settings()
    }

    /// Each kind has what it needs, and nothing is asked for that no kind uses.
    fn check_permissions(&self) -> Result<()> {
        let permissions: HashSet<Permission> = self.permissions.iter().copied().collect();
        let kinds: HashSet<Kind> = self.kinds.iter().copied().collect();
        if kinds.is_empty() || kinds.len() != self.kinds.len() || permissions.len() != self.permissions.len()
        {
            return Err(refuse("kinds and permissions must be listed once each, with at least one kind."));
        }
        let has = |permission| permissions.contains(&permission);
        let events = permissions.iter().any(|p| p.is_event());
        for kind in &kinds {
            let met = match kind {
                Kind::Metadata => has(Permission::MetadataSearch),
                Kind::Content => has(Permission::ContentSearch) && self.content.is_some(),
                Kind::Notifications => events,
                Kind::Automation => permissions.iter().any(|p| p.is_action()),
                Kind::Export => {
                    has(Permission::CatalogRead)
                        && self.export.as_ref().is_some_and(|e| safe_file_name(&e.file_name))
                }
                Kind::Import => has(Permission::FilesImport),
                Kind::Storage => has(Permission::StorageRead),
            };
            if !met {
                return Err(refuse(format!(
                    "a {} plugin is missing a permission or a detail it needs.",
                    format!("{kind:?}").to_lowercase()
                )));
            }
        }
        for permission in &permissions {
            let used = match permission {
                Permission::MetadataSearch | Permission::MetadataMatchMany => kinds.contains(&Kind::Metadata),
                Permission::StorageRead => kinds.contains(&Kind::Storage),
                Permission::ContentSearch => kinds.contains(&Kind::Content),
                Permission::LibrariesRead
                | Permission::LibrariesScan
                | Permission::PodcastsRefresh
                | Permission::BackupsCreate => kinds.contains(&Kind::Automation),
                Permission::CatalogRead => kinds.contains(&Kind::Export),
                Permission::FilesImport => kinds.contains(&Kind::Import),
                _ => kinds.contains(&Kind::Notifications) || kinds.contains(&Kind::Automation),
            };
            if !used {
                return Err(refuse("it asks for a permission that none of its kinds uses."));
            }
        }
        if let Some(every) = self.every_minutes
            && (!kinds.contains(&Kind::Automation) || !(MIN_EVERY..=MAX_EVERY).contains(&every))
        {
            return Err(refuse("every_minutes is for automations, from 15 minutes to a week."));
        }
        Ok(())
    }

    fn check_settings(&self) -> Result<()> {
        if self.settings.len() > MAX_SETTINGS {
            return Err(refuse("it has more than 20 settings."));
        }
        let mut seen = HashSet::new();
        for setting in &self.settings {
            let key_ok = (1..=40).contains(&setting.key.len())
                && setting.key.starts_with(|c: char| c.is_ascii_lowercase())
                && setting.key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            let help_ok = setting.help.as_ref().is_none_or(|h| h.chars().count() <= 300);
            if !key_ok || !seen.insert(&setting.key) || !one_line(&setting.label, 80) || !help_ok {
                return Err(refuse("a setting has a bad or repeated key, or a bad label or help."));
            }
            let choice = setting.kind == SettingType::Choice;
            let options_ok = if choice {
                (1..=MAX_OPTIONS).contains(&setting.options.len())
                    && setting.options.iter().all(|o| one_line(o, 100))
            } else {
                setting.options.is_empty()
            };
            let default_ok = setting
                .default
                .as_ref()
                .is_none_or(|value| setting.kind != SettingType::Secret && accepts(setting, value).is_ok());
            if !options_ok || !default_ok {
                return Err(refuse(format!("the setting {} has bad options or a bad default.", setting.key)));
            }
        }
        Ok(())
    }
}

/// Whether one value fits one setting. The message is for the person who typed it.
fn accepts(setting: &Setting, value: &Value) -> std::result::Result<(), &'static str> {
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|t| t.chars().count() <= MAX_VALUE && !t.chars().any(char::is_control))
            .is_some()
    };
    match setting.kind {
        SettingType::Text | SettingType::Secret => {
            text(value).then_some(()).ok_or("must be one line of at most 2000 characters")
        }
        SettingType::Number => value.as_f64().map(drop).ok_or("must be a number"),
        SettingType::Boolean => value.as_bool().map(drop).ok_or("must be yes or no"),
        SettingType::Choice => value
            .as_str()
            .is_some_and(|chosen| setting.options.iter().any(|o| o == chosen))
            .then_some(())
            .ok_or("must be one of the choices"),
    }
}

fn blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|t| t.trim().is_empty())
}

/// What a person's changes leave stored. A secret that is left out stays as it was; anything
/// else that is left out goes back to its default. A null or empty value removes one.
pub fn apply_settings(
    schema: &[Setting],
    stored: &BTreeMap<String, Value>,
    given: &Map<String, Value>,
) -> Result<BTreeMap<String, Value>> {
    let invalid = |why: String| AppError::invalid("invalid_settings", why);
    if let Some(unknown) = given.keys().find(|key| !schema.iter().any(|s| &s.key == *key)) {
        let unknown: String = unknown.chars().take(40).collect();
        return Err(invalid(format!("This plugin has no setting called {unknown}.")));
    }
    let mut next = BTreeMap::new();
    for setting in schema {
        let value = match given.get(&setting.key) {
            Some(value) => Some(value),
            None if setting.kind == SettingType::Secret => stored.get(&setting.key),
            None => None,
        };
        let value = value.filter(|v| !blank(v));
        if let Some(value) = value {
            accepts(setting, value).map_err(|why| invalid(format!("{} {why}.", setting.label)))?;
            next.insert(setting.key.clone(), value.clone());
        }
        if setting.required && !next.contains_key(&setting.key) && setting.default.is_none() {
            return Err(invalid(format!("{} is required.", setting.label)));
        }
    }
    Ok(next)
}

/// What a plugin is sent: what was chosen, with defaults for the rest. Values that no longer
/// fit, after an update, are left out. `None` while something required is missing.
pub fn effective(schema: &[Setting], stored: &BTreeMap<String, Value>) -> Option<Map<String, Value>> {
    let mut values = Map::new();
    for setting in schema {
        let value =
            stored.get(&setting.key).filter(|v| accepts(setting, v).is_ok()).or(setting.default.as_ref());
        match value {
            Some(value) => drop(values.insert(setting.key.clone(), value.clone())),
            None if setting.required => return None,
            None => {}
        }
    }
    Some(values)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn base() -> Value {
        json!({
            "manifest": 1, "id": "org.example.test", "name": "Test", "version": "1.0.0",
            "protocols": [1], "kinds": ["metadata"], "permissions": ["metadata.search"]
        })
    }

    fn with(key: &str, value: Value) -> Result<Manifest> {
        let mut manifest = base();
        manifest[key] = value;
        Manifest::read(manifest.to_string().as_bytes())
    }

    fn code(result: Result<Manifest>) -> String {
        result.err().map(|e| e.to_string()).unwrap_or_default()
    }

    #[test]
    fn reads_what_it_understands_and_ignores_new_fields() {
        assert!(with("something_new", json!({ "a": 1 })).is_ok());
    }

    #[test]
    fn refuses_other_versions() {
        assert!(code(with("manifest", json!(2))).contains("manifest version 2"));
        assert!(code(with("protocols", json!([2, 3]))).contains("protocol"));
        assert!(with("protocols", json!([1, 2])).is_ok());
    }

    #[test]
    fn refuses_names_that_would_escape_a_folder() {
        for name in ["a/b", "a\\b", "..", ".x", "x.", "", " x", "a\nb", "c:d"] {
            assert!(with("name", json!(name)).is_err(), "{name:?}");
        }
        for id in ["AB", "a b", "../x", "-abc", "ab"] {
            assert!(with("id", json!(id)).is_err(), "{id:?}");
        }
    }

    #[test]
    fn a_kind_needs_its_permission_and_nothing_extra_is_given() {
        assert!(with("permissions", json!([])).is_err());
        assert!(with("permissions", json!(["metadata.search", "catalog.read"])).is_err());
        assert!(with("permissions", json!(["metadata.search", "database.read"])).is_err());
        // Storage needs its own permission, and nothing else comes with it.
        assert!(with("kinds", json!(["storage"])).is_err());
        let storage = json!({
            "manifest": 1, "id": "org.example.test", "name": "Test", "version": "1", "protocols": [1],
            "kinds": ["storage"], "permissions": ["storage.read"]
        });
        assert!(Manifest::read(storage.to_string().as_bytes()).is_ok());
        assert!(with("permissions", json!(["metadata.search", "storage.read"])).is_err());
        let actions = |permissions: Value| {
            let automation = json!({
                "manifest": 1, "id": "org.example.test", "name": "Test", "version": "1", "protocols": [1],
                "kinds": ["automation"], "permissions": permissions
            });
            Manifest::read(automation.to_string().as_bytes()).is_ok()
        };
        // Any one action makes an automation; none does not.
        assert!(actions(json!(["backups.create"])) && actions(json!(["podcasts.refresh"])));
        assert!(!actions(json!(["libraries.read"])));
        assert!(with("kinds", json!([])).is_err());
        let export = json!({
            "manifest": 1, "id": "org.example.test", "name": "Test", "version": "1", "protocols": [1],
            "kinds": ["export"], "permissions": ["catalog.read"],
            "export": { "file_name": "../books.csv" }
        });
        assert!(Manifest::read(export.to_string().as_bytes()).is_err());
    }

    #[test]
    fn settings_are_checked() {
        let schema: Vec<Setting> = serde_json::from_value(json!([
            { "key": "token", "label": "Token", "type": "secret", "required": true },
            { "key": "count", "label": "Count", "type": "number", "default": 3 },
            { "key": "mode", "label": "Mode", "type": "choice", "options": ["a", "b"] }
        ]))
        .unwrap();
        let none = BTreeMap::new();
        let given = |v: Value| v.as_object().cloned().unwrap();
        assert!(apply_settings(&schema, &none, &given(json!({}))).is_err());
        assert!(apply_settings(&schema, &none, &given(json!({ "token": "t", "other": 1 }))).is_err());
        assert!(apply_settings(&schema, &none, &given(json!({ "token": "t", "count": "3" }))).is_err());
        assert!(apply_settings(&schema, &none, &given(json!({ "token": "t", "mode": "c" }))).is_err());
        let stored = apply_settings(&schema, &none, &given(json!({ "token": "t", "mode": "a" }))).unwrap();
        // A secret left out stays; a choice left out goes.
        let again = apply_settings(&schema, &stored, &given(json!({ "count": 5 }))).unwrap();
        assert_eq!(again["token"], "t");
        assert!(!again.contains_key("mode"));
        assert!(apply_settings(&schema, &stored, &given(json!({ "token": "" }))).is_err());
        assert_eq!(effective(&schema, &stored).unwrap()["count"], 3);
        assert!(effective(&schema, &none).is_none());
    }
}
