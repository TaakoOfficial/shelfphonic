# 0024: One launcher for FFmpeg and FFprobe

## Decision

FFmpeg and FFprobe parse files that may have been made to attack them. Every start of either goes
through `shelfphonic_media::launcher`, which limits what the tool can reach and use.

**Everywhere**, including Windows:

| Limit | How |
|---|---|
| Plain audio containers only, so no playlist is followed | `-format_whitelist mov,mp3,flac,ogg,wav,aac` |
| One protocol: `file:` for a file, `http` and `tcp` for a file behind the server's own loopback relay | `-protocol_whitelist`; any other address is refused before a tool starts |
| No single allocation over 256 MiB | `-max_alloc` |
| One decoding and filtering thread | `-threads 1`, `-filter_threads 1` |
| None of the server's environment | Cleared. Kept: `LD_LIBRARY_PATH`, or `SystemRoot` and `windir` on Windows |
| An empty working folder, `tool-work` in the data folder | Inputs and programs are named by full path |
| 60 seconds for a read or a segment; capped output | Enforced by the server; a conversion ends when nothing moves, and at 4 GiB |

**On Windows**, a Job Object owns the whole process tree. Chocolatey starts a forwarding
program that runs the decoder as a child. Killing the forwarder alone can leave FFmpeg
running with both pipes open. The launcher assigns the job before the program runs and
closes it when the operation ends, including on timeout or cancellation.

The job also limits **memory**: the tool and everything it starts may commit 2 GiB together, after
which its allocations fail. The tool is created suspended, put in the job and only then resumed, so
no instruction runs without the limit. If the limit can't be set, the tool is not started. The
`unsafe` calls are in [processkit](https://crates.io/crates/processkit), held to the version that
was looked over.

Windows job objects have **no limit on the size of a file**. For the one step that writes, the
server looks at the size of the output file every 50 ms and ends the job when it is over the limit,
and also fails a tool that finished over it. This is weaker than the Unix limit: the file can
overshoot by what is written between two looks, and only that one file is watched.

**On Unix**, the server starts itself as a small runner that lowers its own limits and then
becomes the tool: 2 GiB of address space, 120 seconds of CPU time (an hour for a conversion), no
growing of any file, 64 open files, no core dump.

**On Linux**, the runner also applies, on x86-64, ARM64 and RISC-V for the second:

- **Landlock**: the tool can read the system's program and library folders (`/usr`, `/lib`,
  `/bin`, the Nix and Guix stores), a few files under `/proc`, `/sys` and `/dev` that libraries
  look at, and the one input. It can write only to `/dev/null`. The database, the keys and other
  books can't be opened. Needs Linux 5.13; TCP ports are limited from 6.7, and signals and
  abstract sockets from 6.12.
- **Seccomp**: no new processes (threads are allowed), no `ptrace`, `kill` or `io_uring`, and no
  sockets at all for a file. For the loopback relay, IPv4 TCP sockets only.

Both are applied as far as the kernel allows, and the log says at start what that is.
`SHELFPHONIC_TOOL_SANDBOX=false` turns these two off, and nothing else.

Putting a new file together for the [audiobook tools](0042-audiobook-tools.md#what-the-launcher-gained)
is the one step that may write: a single file, up to a size limit.

## Why a runner

Limits set on a child after it has started leave a moment without them, and setting them between
`fork` and `exec` needs `unsafe` code. A program that limits itself and then calls `exec` has
neither problem. It is the server's own program, so nothing has to be installed.

## What is not covered

- **Windows** limits memory and lifetime only. There is no limit on processor time (the server's
  own time limits still apply), none by the system on file size, none on writing other files or
  reading any the server's user can read, none on the network, on starting processes or on open
  handles. The 2 GiB is of committed memory, not of address space as on Unix. `win32job` 2.1 offers
  no memory limit, and `job-limits` 0.1 applies its limits after the process has begun (looked at
  in December 2026).
- **macOS** gets the Unix limits only, as far as it honours them (the address space limit
  usually not), and no sandbox. It is not tried in CI.
- The tool still runs as the server's user, without a namespace of its own.
- There is no limit on the number of threads: the kernel counts them per user, so it would
  limit the server too.
- Landlock leaves a file's name, size and times visible, and everything in the system folders
  readable. Media or data kept under `/usr` is not shut off.
- FFmpeg installed outside the system folders finds its own file and the `lib` folders beside
  its `bin`. An install that needs more, such as a wrapper script that starts other programs,
  has to run with the sandbox off.
- Decoders are not restricted by name: the containers allowed hold too many to list without
  losing files that play today.

## Alternatives

Bubblewrap or nsjail would add namespaces, but are programs to install, and need privileges that
a container usually withholds.

## Shared folders on Docker Desktop

Landlock identifies the input by its inode. Two lookups of a Windows path on a shared
folder can return different inodes. The Linux runner opens the book once, checks that it
is a regular file and keeps it open as descriptor 0. Both the Landlock rule and the tool
use `/proc/self/fd/0`. FFmpeg can still seek. A failed open stops the run and never widens
read access. The launcher tests exercise this with their working directory and `TMPDIR`
on the Windows share as well as on a Linux filesystem.
