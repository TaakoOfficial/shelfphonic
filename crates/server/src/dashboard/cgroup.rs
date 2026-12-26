//! The processor and memory limits of the container, from Linux's control groups, versions 1
//! and 2. A limit set on any group above this one holds too, so the tightest is reported.

use std::fs;
use std::path::{Path, PathBuf};

/// Version 1 writes "no limit" as a number near the largest there is.
const NO_LIMIT: u64 = 1 << 60;

/// `None` where nothing limits it, or it could not be read.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Limits {
    /// In processors, so 1.5 is one and a half.
    pub processors: Option<f64>,
    pub memory_bytes: Option<u64>,
    /// What counts towards that limit and could not be had back by dropping file caches.
    pub memory_used_bytes: Option<u64>,
}

/// The folders of this process's group and of those above it, nearest first, for one
/// hierarchy: version 2 if `controller` is None.
fn groups(root: &Path, controller: Option<&str>) -> Vec<PathBuf> {
    let read = |name: &str| fs::read_to_string(root.join("proc/self").join(name)).unwrap_or_default();
    // Lines are `id:controllers:path`, and version 2's is `0::path`.
    let cgroup = read("cgroup");
    let Some(path) = cgroup.lines().find_map(|line| {
        let mut fields = line.splitn(3, ':');
        let (id, controllers, path) = (fields.next()?, fields.next()?, fields.next()?);
        let wanted = match controller {
            Some(name) => controllers.split(',').any(|c| c == name),
            None => id == "0" && controllers.is_empty(),
        };
        wanted.then_some(path)
    }) else {
        return Vec::new();
    };
    // `... root mount-point options - type source super-options`
    let mounts = read("mountinfo");
    let Some((below, mount)) = mounts.lines().find_map(|line| {
        let (before, after) = line.split_once(" - ")?;
        let mut before = before.split(' ').skip(3);
        let (below, mount) = (before.next()?, before.next()?);
        let mut after = after.split(' ');
        let (kind, options) = (after.next()?, after.nth(1).unwrap_or(""));
        let wanted = match controller {
            Some(name) => kind == "cgroup" && options.split(',').any(|o| o == name),
            None => kind == "cgroup2",
        };
        wanted.then(|| (below.to_owned(), mount.to_owned()))
    }) else {
        return Vec::new();
    };
    let mount = root.join(mount.trim_start_matches('/'));
    // What is mounted may begin part of the way down. Inside a container without a namespace
    // of its own, the path is the host's and the mount is already the container's group.
    let rest = path.strip_prefix(below.trim_end_matches('/')).unwrap_or(path).trim_start_matches('/');
    let own = mount.join(rest);
    let mut found = Vec::new();
    let mut at = if own.is_dir() { own } else { mount.clone() };
    loop {
        found.push(at.clone());
        if at == mount || !at.pop() {
            return found;
        }
    }
}

fn text(folder: &Path, name: &str) -> Option<String> {
    Some(fs::read_to_string(folder.join(name)).ok()?.trim().to_owned())
}

fn number(folder: &Path, name: &str) -> Option<u64> {
    text(folder, name)?.parse().ok()
}

/// The value after `key` in a file of `key value` lines.
fn stat(folder: &Path, key: &str) -> Option<u64> {
    text(folder, "memory.stat")?.lines().find_map(|line| {
        let (found, value) = line.split_once(' ')?;
        (found == key).then(|| value.parse().ok())?
    })
}

/// How many processors a list such as `0-3,7` names.
fn listed(list: &str) -> Option<u64> {
    let count = list
        .split(',')
        .map(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            let (first, last): (u64, u64) = (first.trim().parse().ok()?, last.trim().parse().ok()?);
            last.checked_sub(first).map(|between| between + 1)
        })
        .sum::<Option<u64>>()?;
    (count > 0).then_some(count)
}

struct Names {
    memory_limit: &'static str,
    memory_used: &'static str,
    inactive: &'static str,
}

const V1: Names = Names {
    memory_limit: "memory.limit_in_bytes",
    memory_used: "memory.usage_in_bytes",
    inactive: "total_inactive_file",
};
const V2: Names =
    Names { memory_limit: "memory.max", memory_used: "memory.current", inactive: "inactive_file" };

fn memory(folders: &[PathBuf], names: &Names, limits: &mut Limits) {
    let tightest = folders
        .iter()
        .filter_map(|folder| Some((number(folder, names.memory_limit)?, folder)))
        .filter(|(limit, _)| *limit < NO_LIMIT)
        .min_by_key(|(limit, _)| *limit);
    let Some((limit, folder)) = tightest else { return };
    limits.memory_bytes = Some(limit);
    limits.memory_used_bytes = number(folder, names.memory_used)
        .map(|used| used.saturating_sub(stat(folder, names.inactive).unwrap_or(0)));
}

fn smallest(found: impl Iterator<Item = f64>) -> Option<f64> {
    found.filter(|value| *value > 0.0).min_by(f64::total_cmp)
}

/// Reads the limits of the process whose `/proc` and `/sys` are below `root`.
pub(super) fn read(root: &Path) -> Limits {
    let mut limits = Limits::default();
    let unified = groups(root, None);

    let v1 = groups(root, Some("memory"));
    if v1.is_empty() {
        memory(&unified, &V2, &mut limits);
    } else {
        memory(&v1, &V1, &mut limits);
    }

    let v1 = groups(root, Some("cpu"));
    let quota = if v1.is_empty() {
        smallest(unified.iter().filter_map(|folder| {
            // `max 100000` for none, or the time allowed in each period.
            let line = text(folder, "cpu.max")?;
            let (quota, period) = line.split_once(' ')?;
            Some(quota.parse::<f64>().ok()? / period.parse::<f64>().ok().filter(|p| *p > 0.0)?)
        }))
    } else {
        smallest(v1.iter().filter_map(|folder| {
            // A quota of -1 is none, and doesn't parse.
            let quota = number(folder, "cpu.cfs_quota_us")? as f64;
            let period = number(folder, "cpu.cfs_period_us").filter(|p| *p > 0)? as f64;
            Some(quota / period)
        }))
    };
    // The processors the group may run on, which only its own folder needs to say.
    let v1 = groups(root, Some("cpuset"));
    let set = match v1.first() {
        Some(folder) => text(folder, "cpuset.effective_cpus").or_else(|| text(folder, "cpuset.cpus")),
        None => unified.first().and_then(|folder| text(folder, "cpuset.cpus.effective")),
    };
    let set = set.and_then(|list| listed(&list)).map(|count| count as f64);
    limits.processors = smallest(quota.into_iter().chain(set));
    limits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        dir
    }

    const V2_MOUNT: &str = "31 24 0:27 / /sys/fs/cgroup rw,nosuid shared:9 - cgroup2 cgroup2 rw,nsdelegate\n";
    const V1_MOUNTS: &str = "\
33 32 0:28 / /sys/fs/cgroup/memory rw shared:10 - cgroup cgroup rw,memory
34 32 0:29 / /sys/fs/cgroup/cpu,cpuacct rw shared:11 - cgroup cgroup rw,cpu,cpuacct
35 32 0:30 / /sys/fs/cgroup/cpuset rw shared:12 - cgroup cgroup rw,cpuset
";

    #[test]
    fn version_two_in_a_container() {
        let root = tree(&[
            ("proc/self/cgroup", "0::/\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("sys/fs/cgroup/memory.max", "536870912\n"),
            ("sys/fs/cgroup/memory.current", "300000000\n"),
            ("sys/fs/cgroup/memory.stat", "anon 1\ninactive_file 100000000\n"),
            ("sys/fs/cgroup/cpu.max", "150000 100000\n"),
            ("sys/fs/cgroup/cpuset.cpus.effective", "0-7\n"),
        ]);
        let expected = Limits {
            processors: Some(1.5),
            memory_bytes: Some(536_870_912),
            memory_used_bytes: Some(200_000_000),
        };
        assert_eq!(read(root.path()), expected);
    }

    #[test]
    fn version_two_takes_the_tightest_group_above() {
        let root = tree(&[
            ("proc/self/cgroup", "0::/system.slice/books.service\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("sys/fs/cgroup/system.slice/memory.max", "1000000\n"),
            ("sys/fs/cgroup/system.slice/memory.current", "400\n"),
            ("sys/fs/cgroup/system.slice/cpu.max", "200000 100000\n"),
            ("sys/fs/cgroup/system.slice/books.service/memory.max", "max\n"),
            ("sys/fs/cgroup/system.slice/books.service/cpu.max", "max 100000\n"),
            ("sys/fs/cgroup/system.slice/books.service/cpuset.cpus.effective", "0,2-3\n"),
        ]);
        let expected =
            Limits { processors: Some(2.0), memory_bytes: Some(1_000_000), memory_used_bytes: Some(400) };
        assert_eq!(read(root.path()), expected);
    }

    #[test]
    fn version_one_with_the_hosts_path_and_the_containers_mount() {
        let root = tree(&[
            ("proc/self/cgroup", "5:memory:/docker/abc\n4:cpu,cpuacct:/docker/abc\n3:cpuset:/docker/abc\n"),
            ("proc/self/mountinfo", V1_MOUNTS),
            ("sys/fs/cgroup/memory/memory.limit_in_bytes", "268435456\n"),
            ("sys/fs/cgroup/memory/memory.usage_in_bytes", "1000\n"),
            ("sys/fs/cgroup/memory/memory.stat", "total_inactive_file 400\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_quota_us", "50000\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_period_us", "100000\n"),
            ("sys/fs/cgroup/cpuset/cpuset.cpus", "0-1\n"),
        ]);
        let expected =
            Limits { processors: Some(0.5), memory_bytes: Some(268_435_456), memory_used_bytes: Some(600) };
        assert_eq!(read(root.path()), expected);
    }

    #[test]
    fn nothing_limited_and_nothing_there() {
        let root = tree(&[
            ("proc/self/cgroup", "5:memory:/\n4:cpu,cpuacct:/\n"),
            ("proc/self/mountinfo", V1_MOUNTS),
            ("sys/fs/cgroup/memory/memory.limit_in_bytes", "9223372036854771712\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_quota_us", "-1\n"),
            ("sys/fs/cgroup/cpu,cpuacct/cpu.cfs_period_us", "100000\n"),
        ]);
        assert_eq!(read(root.path()), Limits::default());
        assert_eq!(read(tree(&[]).path()), Limits::default());
        for bad in ["", "3-1", "a", "0-"] {
            assert_eq!(listed(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_mount_that_begins_part_of_the_way_down() {
        let root = tree(&[
            ("proc/self/cgroup", "0::/kubepods/pod1/c1\n"),
            ("proc/self/mountinfo", "31 24 0:27 /kubepods/pod1 /sys/fs/cgroup rw - cgroup2 cgroup rw\n"),
            ("sys/fs/cgroup/c1/memory.max", "4096\n"),
            ("sys/fs/cgroup/memory.max", "8192\n"),
        ]);
        assert_eq!(read(root.path()).memory_bytes, Some(4096));
    }
}
