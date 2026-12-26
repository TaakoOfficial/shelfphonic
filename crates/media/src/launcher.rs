//! The one way a media tool is started. FFmpeg and FFprobe read files that may have been made
//! to attack them, so each gets an empty environment and an empty folder to stand in. On Unix
//! it also gets limits on memory, CPU time and writing, and on Linux it can open nothing but
//! the file it was asked about. On Windows a Job Object limits the memory of the tool and what
//! it starts, and the server watches the size of a file being put together.
//! See docs/decisions/0024-media-tool-launcher.md.

#[cfg(unix)]
mod confine;

use std::ffi::OsString;
use std::io;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};

use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};

#[cfg(unix)]
pub use confine::run;

/// The first argument of a program started to confine itself and then become a media tool.
pub const RUNNER_ARG: &str = "__run-media-tool";

/// What a tool stopped by `launcher::run` before it began exits with.
pub const NOT_STARTED: i32 = 126;

/// A tool ready to be given its arguments, with the limits that are put on it as it starts.
/// Start it with [`ToolChild::spawn`]: the command alone carries none of them on Windows.
pub struct ToolCommand {
    command: Command,
    #[cfg(windows)]
    memory: u64,
    /// A file that is being put together, and the most it may grow to.
    #[cfg(windows)]
    ceiling: Option<(PathBuf, u64)>,
}

impl Deref for ToolCommand {
    type Target = Command;

    fn deref(&self) -> &Command {
        &self.command
    }
}

impl DerefMut for ToolCommand {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.command
    }
}

/// How often the size of a file being written is looked at, where the system can't limit it.
#[cfg(windows)]
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// Owns the tool until it exits or its caller stops waiting. A Windows package manager
/// may put a forwarding executable on PATH. Killing only that process leaves the actual
/// decoder running, holding the output pipes open even after a timeout.
pub struct ToolChild {
    child: tokio::process::Child,
    /// The Job Object. Closing it ends everything the tool started.
    #[cfg(windows)]
    group: processkit::ProcessGroup,
    #[cfg(windows)]
    ceiling: Option<(PathBuf, u64)>,
    /// Only for a command that was given a pipe to read from.
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
}

impl ToolChild {
    pub fn spawn(tool: ToolCommand) -> io::Result<Self> {
        let mut command = tool.command;
        #[cfg(windows)]
        let (group, mut child) = {
            let options = processkit::ProcessGroupOptions::default().max_memory(tool.memory);
            // Fails, and starts nothing, if the limit can't be set.
            let group = processkit::ProcessGroup::with_options(options).map_err(io::Error::other)?;
            // Started suspended, so that nothing runs before it is in the job.
            command.kill_on_drop(true);
            let child = group.spawn(command).map_err(io::Error::other)?;
            (group, child)
        };
        #[cfg(not(windows))]
        let mut child = command.kill_on_drop(true).spawn()?;
        Ok(Self {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            #[cfg(windows)]
            group,
            #[cfg(windows)]
            ceiling: tool.ceiling,
        })
    }

    /// What the tool writes about its troubles, if it was given a pipe for it.
    pub fn stderr_pipe(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    /// On Windows, also ends a tool whose file grows past its limit, which is an error
    /// whether it was caught at it or had finished.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        #[cfg(windows)]
        if let Some((path, most)) = &self.ceiling {
            let too_large = || std::fs::metadata(path).is_ok_and(|m| m.len() > *most);
            let refused = || io::Error::new(io::ErrorKind::FileTooLarge, "the file grew past its size limit");
            loop {
                tokio::select! {
                    status = self.child.wait() => {
                        return if too_large() { Err(refused()) } else { status };
                    }
                    () = tokio::time::sleep(LOOK_EVERY) => {
                        if too_large() {
                            self.group.kill_all().map_err(io::Error::other)?;
                            self.child.wait().await?;
                            return Err(refused());
                        }
                    }
                }
            }
        }
        self.child.wait().await
    }
}

/// Variables of the server's own that a tool keeps: where its libraries are, and what
/// Windows needs to open a socket. Nothing else, so no token or proxy setting reaches it.
const KEPT: &[&str] = if cfg!(windows) { &["SystemRoot", "windir"] } else { &["LD_LIBRARY_PATH"] };

/// Variables a tool is given, to keep it from starting a thread or a memory pool per core.
const GIVEN: &[(&str, &str)] =
    &[("MALLOC_ARENA_MAX", "2"), ("OMP_NUM_THREADS", "1"), ("OPENBLAS_NUM_THREADS", "1")];

/// The program that applies the limits, which is this server itself. Only Unix needs one.
#[derive(Debug, Clone)]
pub struct Runner {
    program: PathBuf,
    args: Vec<OsString>,
}

impl Runner {
    pub fn new(program: impl Into<PathBuf>, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        Self { program: program.into(), args: args.into_iter().map(Into::into).collect() }
    }

    /// The running program, for one whose `main` hands [`RUNNER_ARG`] to `launcher::run`.
    pub fn this_program() -> Option<Self> {
        if cfg!(target_os = "linux") {
            // Still the right file if it has been replaced by an upgrade.
            Some(Self::new("/proc/self/exe", [RUNNER_ARG]))
        } else if cfg!(unix) {
            Some(Self::new(std::env::current_exe().ok()?, [RUNNER_ARG]))
        } else {
            None
        }
    }
}

/// The one thing a tool has to get at.
#[derive(Debug, Clone, Copy)]
pub enum Reach<'a> {
    Nothing,
    /// A file, which must be given as a full path.
    File(&'a Path),
    /// A server on this machine's loopback address.
    Loopback(u16),
    /// Named files to read and one file, which must already exist, to write. Only for putting
    /// a new file together. See docs/decisions/0042-audiobook-tools.md.
    Write {
        /// Full paths. The first is the one that may come from a library.
        read: &'a [&'a Path],
        write: &'a Path,
        /// The most the file may grow to.
        most: u64,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes of address space.
    pub memory: u64,
    pub cpu_seconds: u64,
}

#[derive(Debug, Clone)]
pub struct Launcher {
    /// An empty folder the tools run in.
    work_dir: PathBuf,
    runner: Option<Runner>,
    /// Whether the runner shuts off files, the network and new processes, where it can.
    sandbox: bool,
}

impl Launcher {
    pub fn new(work_dir: impl Into<PathBuf>, runner: Option<Runner>, sandbox: bool) -> Self {
        Self { work_dir: work_dir.into(), runner, sandbox }
    }

    /// A command for `tool`, ready for its arguments. Fails if there is no such program.
    pub fn command(&self, tool: &str, reach: Reach<'_>, limits: Limits) -> io::Result<ToolCommand> {
        let tool = find(tool)?;
        let mut command = match &self.runner {
            Some(runner) if cfg!(unix) => {
                let mut command = Command::new(&runner.program);
                command.args(&runner.args);
                command.arg(format!("--memory={}", limits.memory));
                command.arg(format!("--cpu={}", limits.cpu_seconds));
                if !self.sandbox {
                    command.arg("--open");
                }
                match reach {
                    Reach::Nothing => {}
                    Reach::File(path) => {
                        command.arg("--read").arg(path);
                    }
                    Reach::Loopback(port) => {
                        command.arg(format!("--connect={port}"));
                    }
                    Reach::Write { read, write, most } => {
                        for (index, path) in read.iter().enumerate() {
                            command.arg(if index == 0 { "--read" } else { "--also-read" }).arg(path);
                        }
                        command.arg("--write").arg(write);
                        command.arg(format!("--write-limit={most}"));
                    }
                }
                command.arg("--").arg(tool);
                command
            }
            _ => Command::new(tool),
        };
        command.env_clear();
        for name in KEPT {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.envs(GIVEN.iter().copied());
        command.current_dir(&self.work_dir).stdin(Stdio::null()).kill_on_drop(true);
        Ok(ToolCommand {
            command,
            #[cfg(windows)]
            memory: limits.memory,
            #[cfg(windows)]
            ceiling: match reach {
                Reach::Write { write, most, .. } => Some((write.to_owned(), most)),
                _ => None,
            },
        })
    }

    /// What the kernel lets the runner enforce, or None where there is no runner.
    pub async fn report(&self) -> Option<String> {
        let runner = self.runner.as_ref().filter(|_| cfg!(unix))?;
        let mut command = Command::new(&runner.program);
        command.args(&runner.args).arg("--report");
        if !self.sandbox {
            command.arg("--open");
        }
        command.env_clear().stdin(Stdio::null()).kill_on_drop(true);
        let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output());
        let output = output.await.ok()?.ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}

/// The full path of a program, found before the tool gets its own folder and no `PATH`.
/// Entries of `PATH` that depend on the folder the server stands in are passed over.
fn find(tool: &str) -> io::Result<PathBuf> {
    let missing = || io::Error::new(io::ErrorKind::NotFound, "no such program");
    let named = Path::new(tool);
    let candidates: Vec<PathBuf> = if named.components().count() > 1 || named.is_absolute() {
        vec![std::path::absolute(named)?]
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        // Windows has always found a program put beside the server's own, too.
        let beside = std::env::current_exe().ok().filter(|_| cfg!(windows));
        std::env::split_paths(&path)
            .chain(beside.and_then(|exe| exe.parent().map(Path::to_owned)))
            .filter(|d| d.is_absolute())
            .map(|d| d.join(named))
            .collect()
    };
    candidates
        .into_iter()
        .flat_map(|candidate| {
            // Never a script that a command shell would have to read.
            let exe =
                (cfg!(windows) && candidate.extension().is_none()).then(|| candidate.with_extension("exe"));
            [exe, Some(candidate)].into_iter().flatten()
        })
        .find(|candidate| runs(candidate))
        .ok_or_else(missing)
}

#[cfg(unix)]
fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(path: &Path) -> bool {
    path.is_file()
}
