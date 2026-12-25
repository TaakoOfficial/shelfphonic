//! Decodes untrusted artwork once and stores small, known-good JPEGs.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, Limits};

use crate::MediaError;

pub const MAX_SOURCE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_SIDE: u32 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverSize {
    Small,
    Large,
}

impl CoverSize {
    fn width(self) -> u32 {
        match self {
            Self::Small => 400,
            Self::Large => 1200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCover {
    pub hash: String,
    pub width: u32,
    pub height: u32,
}

/// `hash` must come from [`store`]; it is hex, so it is safe in a path.
pub fn path(dir: &Path, hash: &str, size: CoverSize) -> PathBuf {
    let shard = hash.get(..2).unwrap_or("00");
    dir.join(shard).join(format!("{hash}_{}.jpg", size.width()))
}

/// Blocking and CPU-heavy: call from the blocking pool.
pub fn store(dir: &Path, bytes: &[u8]) -> Result<StoredCover, MediaError> {
    let hash = blake3::hash(bytes).to_hex()[..32].to_owned();
    let image = decode(bytes)?;
    let cover = StoredCover { width: image.width(), height: image.height(), hash };
    for size in [CoverSize::Large, CoverSize::Small] {
        let target = path(dir, &cover.hash, size);
        if target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let out = jpeg(&image, size)?;
        // Rename, so a crash cannot leave half an image under the final name.
        let partial = target.with_extension(format!("{:?}.part", std::thread::current().id()));
        std::fs::write(&partial, out)?;
        std::fs::rename(&partial, &target)?;
    }
    Ok(cover)
}

/// An untrusted image as a small JPEG of our own making, to be shown without being kept.
/// Blocking and CPU-heavy.
pub fn preview(bytes: &[u8]) -> Result<Vec<u8>, MediaError> {
    let image = decode(bytes)?;
    jpeg(&image, CoverSize::Small)
}

/// An untrusted picture as a PNG of our own making, no larger than a logo needs to be.
/// Blocking and CPU-heavy.
pub fn logo(bytes: &[u8]) -> Result<Vec<u8>, MediaError> {
    let image = decode(bytes)?;
    let image = if image.width() > 512 || image.height() > 512 {
        image.resize(512, 512, FilterType::Lanczos3)
    } else {
        image
    };
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).map_err(corrupt)?;
    Ok(out.into_inner())
}

fn jpeg(image: &DynamicImage, size: CoverSize) -> Result<Vec<u8>, MediaError> {
    let width = size.width();
    let resized = if image.width() > width {
        image.resize(width, u32::MAX, FilterType::Lanczos3)
    } else {
        image.clone()
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&DynamicImage::ImageRgb8(resized.into_rgb8()))
        .map_err(corrupt)?;
    Ok(out)
}

fn decode(bytes: &[u8]) -> Result<DynamicImage, MediaError> {
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(MediaError::Corrupt("cover image is too large".into()));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(corrupt)
}

fn corrupt(error: image::ImageError) -> MediaError {
    MediaError::Corrupt(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(width, height).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn stores_both_sizes_without_upscaling() {
        let dir = tempfile::tempdir().unwrap();
        let cover = store(dir.path(), &png(800, 1000)).unwrap();
        assert_eq!((cover.width, cover.height), (800, 1000));
        let side = |size| image::image_dimensions(path(dir.path(), &cover.hash, size)).unwrap();
        assert_eq!(side(CoverSize::Small), (400, 500));
        assert_eq!(side(CoverSize::Large), (800, 1000));
    }

    #[test]
    fn refuses_junk_and_huge_images() {
        let dir = tempfile::tempdir().unwrap();
        assert!(store(dir.path(), b"not an image").is_err());
        assert!(store(dir.path(), &png(MAX_SIDE + 1, 1)).is_err());
    }
}
