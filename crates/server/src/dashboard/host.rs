//! The machine: processor, memory and disks, as the operating system reports them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use sysinfo::{Disks, ProcessesToUpdate, System};
use utoipa::ToSchema;

use super::{cgroup, lock};

/// A network drive that has gone away can hold up the system's own answer.
const DISKS: Duration = Duration::from_secs(5);

/// A reading is `None` where the system doesn't give it.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Machine {
    /// Percent of all processors in use over the last interval.
    pub cpu_percent: Option<f32>,
    pub processors: Option<u64>,
    pub memory_used_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    /// Memory the server itself holds, without the media tools it starts.
    pub server_memory_bytes: Option<u64>,
    /// Percent of one processor that the server itself used over the last interval.
    pub server_cpu_percent: Option<f32>,
    /// Processors the container is limited to, such as 1.5. Only on Linux, and only when it is
    /// fewer than the machine has. The figures above are of the whole machine.
    pub container_processors: Option<f64>,
    /// The container's memory limit, when it is less than the machine has.
    pub container_memory_limit_bytes: Option<u64>,
    /// Memory counted against that limit, without file caches that can be dropped.
    pub container_memory_used_bytes: Option<u64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Disk {
    /// What of the server's is on this disk: `Server data`, and names of libraries.
    pub holds: Vec<String>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

#[derive(Default)]
struct Readings {
    system: Option<System>,
    /// How often it has been read. Processor use is a difference between two readings.
    times: u32,
}

#[derive(Default)]
pub struct Host {
    readings: Arc<Mutex<Readings>>,
    /// Apart from the readings, so that asking never waits for one that is being taken.
    last: Arc<Mutex<Machine>>,
}

fn read(readings: &mut Readings) -> Machine {
    if !sysinfo::IS_SUPPORTED_SYSTEM {
        return Machine::default();
    }
    let system = readings.system.get_or_insert_with(System::new);
    system.refresh_cpu_usage();
    system.refresh_memory();
    let own = sysinfo::get_current_pid().ok();
    if let Some(pid) = own {
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    }
    readings.times = readings.times.saturating_add(1);
    let measured = readings.times > 1;
    let process = own.and_then(|pid| system.process(pid));
    let total = Some(system.total_memory()).filter(|&total| total > 0);
    let container =
        if cfg!(target_os = "linux") { cgroup::read(Path::new("/")) } else { cgroup::Limits::default() };
    let memory_limit = container.memory_bytes.filter(|&limit| total.is_none_or(|total| limit < total));
    Machine {
        cpu_percent: (measured && !system.cpus().is_empty()).then(|| system.global_cpu_usage()),
        processors: Some(system.cpus().len() as u64).filter(|&n| n > 0),
        memory_used_bytes: total.map(|_| system.used_memory()),
        memory_total_bytes: total,
        server_memory_bytes: process.map(sysinfo::Process::memory).filter(|&bytes| bytes > 0),
        server_cpu_percent: process.map(sysinfo::Process::cpu_usage).filter(|_| measured),
        container_processors: container
            .processors
            .filter(|&limit| system.cpus().is_empty() || limit < system.cpus().len() as f64),
        container_memory_used_bytes: memory_limit.and(container.memory_used_bytes),
        container_memory_limit_bytes: memory_limit,
    }
}

impl Host {
    pub async fn refresh(&self) {
        let (readings, last) = (self.readings.clone(), self.last.clone());
        // Reading the system blocks.
        let _ = tokio::task::spawn_blocking(move || {
            let machine = read(&mut lock(&readings));
            *lock(&last) = machine;
        })
        .await;
    }

    pub fn machine(&self) -> Machine {
        lock(&self.last).clone()
    }
}

/// The disk a folder is on is the one mounted nearest above it.
fn mounted_on<'a>(
    folder: &Path,
    mounts: impl Iterator<Item = (&'a Path, u64, u64)>,
) -> Option<(PathBuf, u64, u64)> {
    mounts
        .filter(|(mount, total, _)| *total > 0 && folder.starts_with(mount))
        .max_by_key(|(mount, ..)| mount.as_os_str().len())
        .map(|(mount, total, free)| (mount.to_owned(), total, free))
}

/// The disks that hold the folders named, each disk once. None if the system didn't answer.
pub async fn disks(folders: Vec<(String, PathBuf)>) -> Option<Vec<Disk>> {
    if !sysinfo::IS_SUPPORTED_SYSTEM {
        return None;
    }
    let reading = tokio::task::spawn_blocking(move || {
        let disks = Disks::new_with_refreshed_list();
        let mut found: Vec<(Option<PathBuf>, Disk)> = Vec::new();
        for (name, folder) in folders {
            let on = dunce::canonicalize(&folder).ok().and_then(|folder| {
                let mounts = disks.iter().map(|d| (d.mount_point(), d.total_space(), d.available_space()));
                mounted_on(&folder, mounts)
            });
            let (mount, total_bytes, free_bytes) = match on {
                Some((mount, total, free)) => (Some(mount), Some(total), Some(free)),
                None => (None, None, None),
            };
            match found.iter_mut().find(|(seen, _)| mount.is_some() && *seen == mount) {
                Some((_, disk)) if disk.holds.contains(&name) => {}
                Some((_, disk)) => disk.holds.push(name),
                None => found.push((mount, Disk { holds: vec![name], total_bytes, free_bytes })),
            }
        }
        found.into_iter().map(|(_, disk)| disk).collect()
    });
    tokio::time::timeout(DISKS, reading).await.ok()?.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_on_the_nearest_mount() {
        let mounts = [("/", 10, 1), ("/srv/books", 20, 2), ("/srv/boo", 30, 3)];
        let on = |folder: &str| {
            let mounts = mounts.iter().map(|(m, t, f)| (Path::new(m), *t, *f));
            mounted_on(Path::new(folder), mounts).map(|found| found.1)
        };
        assert_eq!(on("/srv/books/a"), Some(20));
        assert_eq!(on("/srv/other"), Some(10));
        assert_eq!(on("relative"), None);
    }

    #[tokio::test]
    async fn folders_on_one_disk_are_one_entry_and_a_missing_one_is_not_measured() {
        let dir = tempfile::tempdir().unwrap();
        let folders = vec![
            ("Server data".to_owned(), dir.path().to_owned()),
            ("Books".to_owned(), dir.path().to_owned()),
            ("Gone".to_owned(), dir.path().join("nowhere")),
        ];
        let Some(found) = disks(folders).await else { return };
        assert_eq!(found.last().unwrap().holds, ["Gone"]);
        assert_eq!(found.last().unwrap().total_bytes, None);
    }
}
