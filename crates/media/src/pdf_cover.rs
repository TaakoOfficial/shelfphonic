//! A picture of a PDF's first page, to stand for a cover it doesn't have.
//!
//! Drawing a PDF means running a large parser over a file that may have been made to attack it,
//! so it is not done here. Poppler's `pdftoppm` does it, a program of its own that is started
//! through the [launcher](crate::launcher) with the limits FFmpeg gets. It is not part of
//! Shelfphonic, and without it such books simply have no cover. See
//! docs/decisions/0026-ebook-details.md.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

use crate::launcher::{Launcher, Limits, Reach, ToolChild};
use crate::{MediaError, cover};

const TOOL: &str = "pdftoppm";
/// The longer side of the picture, in pixels, whatever the size of the page.
const SIDE: u32 = 1200;
const LIMITS: Limits = Limits { memory: 1 << 30, cpu_seconds: 30 };
const TIMEOUT: Duration = Duration::from_secs(30);

/// Whether the program named can be started at all.
pub fn available(launcher: &Launcher, program: &str) -> bool {
    launcher.command(program, Reach::Nothing, LIMITS).is_ok()
}

/// The first page as a JPEG. `path` must be a full path.
pub async fn render(launcher: &Launcher, program: &str, path: &Path) -> Result<Vec<u8>, MediaError> {
    let path = std::path::absolute(path)?;
    let mut command = launcher.command(program, Reach::File(&path), LIMITS).map_err(start)?;
    command
        .args(["-q", "-f", "1", "-l", "1", "-singlefile", "-scale-to"])
        .arg(SIDE.to_string())
        .arg("-jpeg")
        .arg(&path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = ToolChild::spawn(command).map_err(start)?;
    let drawn = async {
        let mut picture = Vec::new();
        let out = child.stdout.take().ok_or_else(|| io::Error::other("no output"))?;
        out.take(cover::MAX_SOURCE_BYTES + 1).read_to_end(&mut picture).await?;
        // Checked before waiting: a tool stopped here would otherwise wait to write the rest.
        if picture.len() as u64 > cover::MAX_SOURCE_BYTES {
            return Ok(None);
        }
        Ok::<_, io::Error>(child.wait().await?.success().then_some(picture))
    };
    match tokio::time::timeout(TIMEOUT, drawn).await {
        Ok(Ok(Some(picture))) if !picture.is_empty() => Ok(picture),
        Ok(Ok(_)) => Err(MediaError::Corrupt("the first page could not be drawn".into())),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(MediaError::Timeout),
    }
}

fn start(error: io::Error) -> MediaError {
    match error.kind() {
        io::ErrorKind::NotFound => MediaError::ToolUnavailable(TOOL),
        _ => error.into(),
    }
}
