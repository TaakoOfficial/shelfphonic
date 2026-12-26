//! What a program does to itself before it becomes a media tool. Everything here is inherited
//! through `exec` and can't be undone by the tool.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use super::NOT_STARTED;

/// Files a tool may have open at once. Loading its libraries takes one at a time.
const OPEN_FILES: u64 = 64;

#[derive(Debug, Default)]
// Only the Linux sandbox looks at what is to be read and where to connect.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Order {
    memory: Option<u64>,
    cpu_seconds: Option<u64>,
    /// Leave files, the network and processes as they are.
    open: bool,
    /// Say what can be enforced and stop.
    report: bool,
    read: Option<PathBuf>,
    /// Further files, made by the server itself, that are read while one is put together.
    also_read: Vec<PathBuf>,
    /// The one file that may be written, and how large it may grow.
    write: Option<PathBuf>,
    write_limit: u64,
    connect: Option<u16>,
    tool: Option<PathBuf>,
    args: Vec<OsString>,
}

/// Takes the arguments after [`super::RUNNER_ARG`]. Returns only if the tool was not started.
pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let failed = |why: String| {
        eprintln!("cannot start the media tool: {why}");
        ExitCode::from(NOT_STARTED as u8)
    };
    let mut order = Order::default();
    while let Some(arg) = args.next() {
        let text = arg.to_str().unwrap_or_default();
        let number = |value: &str| value.parse::<u64>().ok();
        match text.split_once('=').unwrap_or((text, "")) {
            ("--memory", value) => order.memory = number(value),
            ("--cpu", value) => order.cpu_seconds = number(value),
            ("--connect", value) => order.connect = value.parse().ok(),
            ("--open", _) => order.open = true,
            ("--report", _) => order.report = true,
            ("--read", _) => order.read = args.next().map(PathBuf::from),
            ("--also-read", _) => order.also_read.extend(args.next().map(PathBuf::from)),
            ("--write", _) => order.write = args.next().map(PathBuf::from),
            ("--write-limit", value) => order.write_limit = number(value).unwrap_or_default(),
            ("--", _) => {
                order.tool = args.next().map(PathBuf::from);
                order.args = args.collect();
                break;
            }
            _ => return failed("an argument it doesn't know".into()),
        }
    }

    limit(Resource::Core, 0);
    limit(Resource::Nofile, OPEN_FILES);
    let sandbox = if order.open {
        "off".to_owned()
    } else {
        match sandbox(&mut order) {
            Ok(applied) => applied,
            Err(why) => return failed(why),
        }
    };
    if order.report {
        println!("{sandbox}");
        return ExitCode::SUCCESS;
    }
    // A tool writes only to the pipes it was given, which this doesn't touch, unless it was
    // started to put a file together.
    limit(Resource::Fsize, if order.write.is_some() { order.write_limit } else { 0 });
    if let Some(seconds) = order.cpu_seconds {
        limit(Resource::Cpu, seconds);
    }
    if let Some(bytes) = order.memory {
        limit(Resource::As, bytes);
    }
    let Some(tool) = order.tool else { return failed("no program was named".into()) };
    failed(Command::new(tool).args(order.args).exec().to_string())
}

/// Lowers a limit, never raising one the server already runs under. macOS doesn't honour
/// all of them, so a refusal is not an error.
fn limit(resource: Resource, to: u64) {
    let to = getrlimit(resource).maximum.map_or(to, |maximum| maximum.min(to));
    let _ = setrlimit(resource, Rlimit { current: Some(to), maximum: Some(to) });
}

#[cfg(not(target_os = "linux"))]
fn sandbox(_: &Order) -> Result<String, String> {
    Ok("not available on this system".into())
}

#[cfg(target_os = "linux")]
fn sandbox(order: &mut Order) -> Result<String, String> {
    linux::pin_input(order).map_err(|e| format!("opening the media file: {e}"))?;
    let files = linux::files(order).map_err(|e| format!("Landlock: {e}"))?;
    if order.write.is_some() && files == "not enforced" {
        return Err("Landlock: this system can't confine what the tool writes".into());
    }
    let calls = linux::calls(order.connect.is_some())?;
    Ok(format!("files: {files}; system calls: {calls}"))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs::File;
    use std::path::{Path, PathBuf};

    use landlock::{
        ABI, Access, AccessFs, AccessNet, NetPort, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetError,
        RulesetStatus, Scope, path_beneath_rules,
    };
    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch, apply_filter, sock_filter,
    };

    use super::Order;

    /// Where programs and their libraries are installed. Media, the database and keys are
    /// expected to be elsewhere.
    const SYSTEM: &[&str] = &[
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/nix/store",
        "/gnu/store",
        "/etc/ld.so.cache",
        "/etc/ld.so.preload",
        "/etc/alternatives",
        // Which fonts there are, for drawing a PDF's page. The fonts themselves are in /usr.
        "/etc/fonts",
        "/var/cache/fontconfig",
        "/etc/ld-musl-x86_64.path",
        "/etc/ld-musl-aarch64.path",
        "/dev/urandom",
        "/proc/self",
        "/proc/cpuinfo",
        "/proc/meminfo",
        "/proc/sys/vm/overcommit_memory",
        "/sys/devices/system/cpu",
    ];

    /// Libraries kept beside a tool that was installed somewhere of its own.
    fn beside(tool: &Path) -> Vec<PathBuf> {
        let mut found = vec![tool.to_owned()];
        if let Ok(real) = tool.canonicalize() {
            found.push(real);
        }
        let libraries: Vec<PathBuf> = found
            .iter()
            .filter_map(|path| path.parent().filter(|d| d.ends_with("bin"))?.parent())
            .filter(|prefix| prefix.parent().is_some())
            .flat_map(|prefix| [prefix.join("lib"), prefix.join("lib64")])
            .collect();
        found.extend(libraries);
        if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
            found.extend(std::env::split_paths(&path).filter(|d| d.is_absolute()));
        }
        found
    }

    /// A second lookup on a host share can return a different inode. Name the same open
    /// file to Landlock and FFmpeg. Unlike a pipe this still lets FFmpeg seek.
    pub fn pin_input(order: &mut Order) -> std::io::Result<()> {
        let Some(input) = order.read.take() else { return Ok(()) };
        let file = File::open(&input)?;
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::other("expected a regular file"));
        }
        rustix::stdio::dup2_stdin(file)?;
        let mut name = OsString::from("file:");
        name.push(&input);
        for arg in &mut order.args {
            if *arg == name {
                *arg = "file:/proc/self/fd/0".into();
            } else if Path::new(arg) == input {
                // Poppler takes a plain path.
                *arg = "/proc/self/fd/0".into();
            }
        }
        order.read = Some("/proc/self/fd/0".into());
        Ok(())
    }

    /// Landlock: reading the system and the one input, and at most one TCP port. Kernels
    /// older than 5.13 have none of it, and older than 6.7 nothing for the network.
    pub fn files(order: &Order) -> Result<&'static str, RulesetError> {
        let abi = ABI::V6;
        let handled = AccessFs::from_all(abi);
        let read = AccessFs::from_read(abi);
        let null = AccessFs::ReadFile | AccessFs::WriteFile;
        let mut ruleset = Ruleset::default()
            .handle_access(handled)?
            .handle_access(AccessNet::from_all(abi))?
            .scope(Scope::from_all(abi))?
            .create()?
            .add_rules(path_beneath_rules(SYSTEM, read))?
            .add_rules(path_beneath_rules(["/dev/null"], null))?;
        if let Some(tool) = &order.tool {
            ruleset = ruleset.add_rules(path_beneath_rules(beside(tool), read))?;
        }
        if let Some(input) = &order.read {
            ruleset = ruleset.add_rules(path_beneath_rules([input], AccessFs::ReadFile))?;
        }
        for input in &order.also_read {
            ruleset = ruleset.add_rules(path_beneath_rules([input], AccessFs::ReadFile))?;
        }
        if let Some(output) = &order.write {
            // Not its folder: nothing can be made, renamed or removed.
            let write = AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::Truncate;
            ruleset = ruleset.add_rules(path_beneath_rules([output], write))?;
        }
        if let Some(port) = order.connect {
            ruleset = ruleset.add_rule(NetPort::new(port, AccessNet::ConnectTcp))?;
        }
        Ok(match ruleset.restrict_self()?.ruleset {
            RulesetStatus::FullyEnforced => "enforced",
            RulesetStatus::PartiallyEnforced => "partly enforced",
            RulesetStatus::NotEnforced => "not enforced",
        })
    }

    /// x32 calls report the same processor but have numbers of their own, which the lists in
    /// `calls` would let by, so all of them are refused.
    #[cfg(target_arch = "x86_64")]
    fn no_x32() -> BpfProgram {
        /// Set in the number of every x32 call.
        const X32: u32 = 0x4000_0000;
        let step = |code: u32, jt, jf, k| sock_filter { code: code as u16, jt, jf, k };
        vec![
            // The call's number is the first thing the filter is shown.
            step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
            step(libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K, 0, 1, X32),
            step(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
            step(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
        ]
    }

    /// Seccomp: no new processes, no reaching into others, and no sockets unless there is a
    /// loopback address to read, and then only TCP ones.
    pub fn calls(network: bool) -> Result<&'static str, String> {
        let Ok(arch) = TargetArch::try_from(std::env::consts::ARCH) else {
            return Ok("not available on this processor");
        };
        let said = |e: &dyn std::fmt::Display| format!("seccomp: {e}");
        let when =
            |arg, length, op, value| SeccompRule::new(vec![SeccompCondition::new(arg, length, op, value)?]);
        let mut denied: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        for call in [libc::SYS_ptrace, libc::SYS_process_vm_readv, libc::SYS_process_vm_writev] {
            denied.insert(call, Vec::new());
        }
        for call in [libc::SYS_kill, libc::SYS_tkill, libc::SYS_pidfd_send_signal, libc::SYS_pidfd_getfd] {
            denied.insert(call, Vec::new());
        }
        // The C library signals its own threads with these. `exec` keeps this process's number.
        let own = u64::from(std::process::id());
        for call in [libc::SYS_tgkill, libc::SYS_rt_sigqueueinfo, libc::SYS_rt_tgsigqueueinfo] {
            let other = when(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Ne, own).map_err(|e| said(&e))?;
            denied.insert(call, vec![other]);
        }
        // Zero is how a process names itself; anything else would change another's limits.
        let other = when(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Ne, 0).map_err(|e| said(&e))?;
        denied.insert(libc::SYS_prlimit64, vec![other]);
        // Would open sockets without the call that is checked below.
        denied.insert(libc::SYS_io_uring_setup, Vec::new());
        #[cfg(target_arch = "x86_64")]
        for call in [libc::SYS_fork, libc::SYS_vfork] {
            denied.insert(call, Vec::new());
        }
        // Threads are wanted; anything else that `clone` makes is a new process.
        let thread = libc::CLONE_THREAD as u64;
        let process =
            when(0, SeccompCmpArgLen::Qword, SeccompCmpOp::MaskedEq(thread), 0).map_err(|e| said(&e))?;
        denied.insert(libc::SYS_clone, vec![process]);
        let sockets = if network {
            let other = |op, arg, value| when(arg, SeccompCmpArgLen::Dword, op, value).map_err(|e| said(&e));
            // The low bits are the kind of socket; the rest are flags.
            let kind = SeccompCmpOp::MaskedEq(0xf);
            vec![
                other(SeccompCmpOp::Ne, 0, libc::AF_INET as u64)?,
                other(kind.clone(), 1, libc::SOCK_DGRAM as u64)?,
                other(kind, 1, libc::SOCK_RAW as u64)?,
            ]
        } else {
            Vec::new()
        };
        denied.insert(libc::SYS_socket, sockets);

        // `clone3` hides its flags from a filter. Saying it doesn't exist makes the C
        // library use `clone` instead.
        let unknown = BTreeMap::from([(libc::SYS_clone3, Vec::new())]);
        #[cfg(target_arch = "x86_64")]
        if apply_filter(&no_x32()).is_err() {
            return Ok("not enforced");
        }
        for (rules, error) in [(denied, libc::EPERM), (unknown, libc::ENOSYS)] {
            let refused = SeccompAction::Errno(error as u32);
            let filter =
                SeccompFilter::new(rules, SeccompAction::Allow, refused, arch).map_err(|e| said(&e))?;
            let program = BpfProgram::try_from(filter).map_err(|e| said(&e))?;
            if apply_filter(&program).is_err() {
                return Ok("not enforced");
            }
        }
        Ok("enforced")
    }
}
