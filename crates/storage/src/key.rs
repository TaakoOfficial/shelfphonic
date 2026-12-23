use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid object key")]
pub struct InvalidKey;

/// A validated relative path: `/`-separated, no `.`/`..`, not absolute.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectKey(String);

impl ObjectKey {
    pub fn new(raw: impl Into<String>) -> Result<Self, InvalidKey> {
        let raw = raw.into();
        if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
            return Err(InvalidKey);
        }
        let bad_part = |part: &str| {
            part.is_empty()
                || part == "."
                || part == ".."
                // Separators, drive letters and alternate data streams on Windows;
                // ordinary filename characters elsewhere.
                || (cfg!(windows) && part.contains(['\\', ':']))
        };
        if raw.split('/').any(bad_part) {
            return Err(InvalidKey);
        }
        Ok(Self(raw))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The containing folder, or `""` at the root.
    pub fn parent(&self) -> &str {
        self.0.rsplit_once('/').map_or("", |(dir, _)| dir)
    }

    /// Lower-cased extension without the dot. Dotfiles have none.
    pub fn extension(&self) -> Option<String> {
        self.file_name()
            .rsplit_once('.')
            .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
            .map(|(_, ext)| ext.to_ascii_lowercase())
    }
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_anything_that_could_escape_the_root() {
        for bad in ["", "/etc/passwd", "../x", "a/../b", "a/./b", "a//b", "a/", "a\0b", ".."] {
            assert!(ObjectKey::new(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_separators_drives_and_streams() {
        for bad in ["..\\x", "C:", "C:/x", "a\\b", "file.mp3:stream"] {
            assert!(ObjectKey::new(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn splits_names() {
        let key = ObjectKey::new("A/B..C/Track 01.MP3").unwrap();
        assert_eq!(key.file_name(), "Track 01.MP3");
        assert_eq!(key.parent(), "A/B..C");
        assert_eq!(key.extension().as_deref(), Some("mp3"));
        assert_eq!(ObjectKey::new(".hidden").unwrap().extension(), None);
    }
}
