"""Run a Shelfphonic image against real WebDAV storage with Docker and Python."""

import json
import subprocess
import sys
import time
import urllib.error
import urllib.request

from server import PORT, Server, docker


RCLONE = "rclone/rclone:1.70.3"
BOOK = "Audio Books/Ann Lee/Tides #1/01 + 100% & café.mp3"


def wait_ready(dav):
    for _ in range(40):
        if docker("exec", dav, "sh", "-c", "nc -z 127.0.0.1 8080 && echo ready", check=False) == "ready":
            return
        time.sleep(0.25)
    raise SystemExit("rclone did not start")


def check(server, dav):
    # rclone shares only the test server's network namespace. No WebDAV port is published.
    docker(
        "run", "--detach", "--name", dav, "--network", f"container:{server.name}",
        "-v", f"{server.name}-books:/source:ro", RCLONE, "serve", "webdav", "/source",
        "--addr", "127.0.0.1:8080", "--read-only", "--user", "reader", "--pass", "test-only",
    )
    wait_ready(dav)

    address = "http://127.0.0.1:8080/Audio%20Books"
    settings = {"address": address, "username": "reader", "password": "wrong"}
    body = {"name": "Remote", "webdav": settings}
    try:
        server.call("POST", "/libraries", body)
    except urllib.error.HTTPError as error:
        detail = json.load(error)["error"]
        assert error.code == 422 and detail["code"] == "webdav_unreachable", detail
        assert "refused the user name or password" in detail["message"], detail
    else:
        raise AssertionError("a library was created with the wrong password")
    settings["password"] = "test-only"
    library = server.call("POST", "/libraries", body)
    assert library["locations"][0]["kind"] == "webdav"
    assert "test-only" not in json.dumps(library)
    job = server.wait_scan()
    assert job["progress"]["added"] == 1 and not job["progress"]["unreadable_files"], job
    works = server.call("GET", "/works")
    assert works["total"] == 1 and works["items"][0]["title"] == "Tides", works
    print("ok: authenticated WebDAV scan reads tags under an escaped path")

    work = server.call("GET", f"/works/{works['items'][0]['id']}")
    file = work["editions"][0]["files"][0]["id"]
    original = subprocess.check_output(["docker", "exec", dav, "cat", f"/source/{BOOK}"])
    request = urllib.request.Request(
        f"http://127.0.0.1:{PORT}/api/v1/files/{file}/stream",
        headers={"Authorization": f"Bearer {server.token}", "Range": "bytes=4096-8191"},
    )
    with urllib.request.urlopen(request, timeout=10) as response:
        assert response.status == 206
        assert response.headers["Content-Range"] == f"bytes 4096-8191/{len(original)}"
        assert response.read() == original[4096:8192]
    print("ok: seeking returns the requested bytes")

    scan = f"/libraries/{library['id']}/scan"
    docker("stop", "--time", "5", dav)
    server.call("POST", scan, {})
    offline = server.wait_scan(expected="failed")
    assert not offline["progress"]["missing"], offline
    assert server.call("GET", "/libraries")[0]["missing_count"] == 0
    assert server.call("GET", "/works")["items"][0]["id"] == work["id"]
    print("ok: an outage leaves the book in the library")

    docker("start", dav)
    wait_ready(dav)
    server.call("POST", scan, {})
    job = server.wait_scan()
    assert job["progress"]["unchanged"] == 1, job
    print("ok: after recovery a manual scan recognises the unchanged file")


with Server(sys.argv[1]) as server:
    server.options += ["-e", "SHELFPHONIC_OUTBOUND_ALLOW=127.0.0.1/32"]
    server.books(
        "mkdir -p 'Audio Books/Ann Lee/Tides #1'; "
        "ffmpeg -v error -f lavfi -i sine=duration=10 -metadata album=Tides "
        f"-metadata artist='Ann Lee' '{BOOK}'; "
        "echo %PDF-1.4 > outside.pdf"
    )
    server.start()
    server.sign_in("/setup")
    dav = f"{server.name}-dav"
    try:
        check(server, dav)
    except urllib.error.HTTPError as error:
        raise SystemExit(f"{error}: {error.read().decode()}") from error
    finally:
        docker("rm", "--force", "--volumes", dav, check=False)
