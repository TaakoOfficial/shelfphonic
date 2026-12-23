use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const SAMPLE: u64 = 64 * 1024;

/// Identifies a file across renames without reading all of it: its size plus its first
/// and last 64 KiB. Not proof of identical content.
pub fn file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut buffer = Vec::new();
    (&mut file).take(SAMPLE).read_to_end(&mut buffer)?;
    hasher.update(&buffer);
    if size > SAMPLE {
        file.seek(SeekFrom::Start(size.saturating_sub(SAMPLE).max(SAMPLE)))?;
        buffer.clear();
        (&mut file).take(SAMPLE).read_to_end(&mut buffer)?;
        hasher.update(&buffer);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Combines file fingerprints regardless of order or names.
pub fn combine<'a>(files: impl IntoIterator<Item = &'a str>) -> String {
    let mut files: Vec<&str> = files.into_iter().collect();
    files.sort_unstable();
    let mut hasher = blake3::Hasher::new();
    for file in files {
        hasher.update(file.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_changes_at_either_end_and_ignores_names() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, data: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, data).unwrap();
            file(&path).unwrap()
        };
        let mut data = vec![7u8; 200_000];
        let original = write("a", &data);
        assert_eq!(original, write("b", &data));
        data[199_999] = 8;
        assert_ne!(original, write("c", &data));
        data.pop();
        assert_ne!(original, write("d", &data));
        assert_eq!(combine(["x", "y"]), combine(["y", "x"]));
    }
}
