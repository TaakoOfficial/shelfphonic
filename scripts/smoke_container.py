"""Checks a built image the way it is deployed: python scripts/smoke_container.py IMAGE"""

import sys
import time

from server import Server, docker

with Server(sys.argv[1]) as server:
    server.options += ["-e", "SHELFPHONIC_WATCH_DELAY=2"]
    server.books(
        "mkdir -p 'Mary Shelley/Frankenstein' 'Jane Austen'; "
        "ffmpeg -v error -f lavfi -i sine=duration=2 -metadata album=Frankenstein "
        "-metadata artist='Mary Shelley' 'Mary Shelley/Frankenstein/01.mp3'; "
        "echo %PDF-1.4 > 'Jane Austen/Emma.pdf'"
    )
    server.start()
    assert docker("exec", server.name, "id", "-u") == "1000", "must not run as root"
    server.sign_in("/setup")
    job = server.scan_books()
    assert job["progress"]["added"] == 2 and not job["progress"]["unreadable_files"], job
    print("ok: runs as an ordinary user on a read-only system and scans")

    applied = [line for line in server.log().splitlines() if "FFmpeg and FFprobe are limited" in line]
    assert applied and "system calls: enforced" in applied[0], server.log()
    print(f"ok: {applied[0].split('sandbox=')[-1]}")

    for _ in range(60):
        health = docker("inspect", "--format", "{{.State.Health.Status}}", server.name)
        if health == "healthy":
            break
        time.sleep(1)
    assert health == "healthy", health
    print("ok: reports healthy")

    started = time.monotonic()
    docker("stop", "--time", "20", server.name)
    code = docker("inspect", "--format", "{{.State.ExitCode}}", server.name)
    assert code == "0", f"exit code {code}\n{docker('logs', server.name)}"
    print(f"ok: stops cleanly in {time.monotonic() - started:.1f} s")

    server.command("backup", "/data/backup.db")
    server.command("check", "/data/backup.db")
    # Enable the schedule on an existing installation. Reuse both volumes.
    docker("rm", server.name)
    server.options += ["-e", "SHELFPHONIC_BACKUP_INTERVAL_HOURS=24", "-e", "SHELFPHONIC_BACKUP_KEEP=1"]
    server.start()
    server.sign_in()
    assert server.call("GET", "/works")["total"] == 2
    print("ok: keeps its data across a restart")

    for _ in range(40):
        files = docker("exec", server.name, "ls", "/data/backups", check=False).splitlines()
        if len(files) == 1 and files[0].startswith("auto-") and files[0].endswith(".db"):
            break
        time.sleep(0.25)
    else:
        raise SystemExit(f"no scheduled snapshot:\n{server.log()}")
    snapshot = f"/data/backups/{files[0]}"
    server.command("check", snapshot)
    assert docker("exec", server.name, "stat", "-c", "%a", snapshot) == "600"
    print("ok: scheduled snapshot is private and passes the integrity check")

    library = server.call("GET", "/libraries")[0]["id"]
    server.call("DELETE", f"/libraries/{library}")
    assert server.call("GET", "/works")["total"] == 0
    docker("stop", "--time", "20", server.name)
    server.command("restore", snapshot)
    server.command("check")
    docker("start", server.name)
    server.wait_ready()
    server.sign_in()
    assert server.call("GET", "/works")["total"] == 2
    assert docker("exec", server.name, "ls", "/data/backups").splitlines() == files
    print("ok: the scheduled backup restores the library and survives a restart")

    # Nothing has been scanned since the restart, so only a change notification can find this.
    jobs = len(server.call("GET", "/jobs"))
    server.books("echo %PDF-1.4 > 'Jane Austen/Persuasion.pdf'")
    for _ in range(100):
        if server.call("GET", "/works")["total"] == 3:
            break
        time.sleep(0.2)
    else:
        raise SystemExit(f"a new book was not noticed:\n{docker('logs', server.name)}")
    time.sleep(5)  # Scanning reads every book, which must not count as another change.
    assert len(server.call("GET", "/jobs")) == jobs + 1
    print("ok: notices a book added while it runs")
