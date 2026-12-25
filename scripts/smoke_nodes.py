"""Starts the Compose files with a streaming node on a built image, and plays a book through it:
python scripts/smoke_nodes.py IMAGE"""

import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
IMAGE = sys.argv[1]
PROJECT = "shelfphonic-smoke-nodes"
PORT = os.environ.get("SHELFPHONIC_PORT", "14288")
NODE_PORT = os.environ.get("SHELFPHONIC_NODE_PORT", "14289")
PRIMARY = f"http://127.0.0.1:{PORT}"
NODE = f"http://localhost:{NODE_PORT}"
PASSWORD = "correct horse battery"


class Stay(urllib.request.HTTPRedirectHandler):
    """Redirects are what is being checked, so they are not followed."""

    def redirect_request(self, *args):
        return None


opener = urllib.request.build_opener(Stay)


def call(url, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    sent = {"content-type": "application/json", **(headers or {})}
    try:
        with opener.open(urllib.request.Request(url, data, sent), timeout=30) as response:
            return response.status, response.headers, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers, error.read()


def api(path, token="", body=None):
    headers = {"authorization": f"Bearer {token}"} if token else None
    status, _, content = call(f"{PRIMARY}/api/v1{path}", body, headers)
    assert status < 300, f"{path}: {status} {content!r}"
    return json.loads(content) if content else None


def until(what, check, seconds=30):
    end = time.monotonic() + seconds
    while not (found := check()):
        assert time.monotonic() < end, f"timed out waiting for {what}"
        time.sleep(0.5)
    return found


with tempfile.TemporaryDirectory() as folder:
    token = secrets.token_hex(32)
    nodes = Path(folder, "nodes.json")
    nodes.write_text(json.dumps([{"name": "node-1", "url": NODE, "token": token}]))
    nodes.chmod(0o644)
    # The image under test, and a volume in place of a folder of books on this computer.
    override = Path(folder, "override.yml")
    override.write_text(
        f"services:\n"
        f"  shelfphonic:\n    image: {IMAGE}\n    volumes:\n      - books:/books:ro\n"
        f"  node:\n    image: {IMAGE}\n    volumes:\n      - books:/books:ro\n"
        f"volumes:\n  books:\n"
    )
    environment = {
        **os.environ,
        "SHELFPHONIC_PORT": PORT,
        "SHELFPHONIC_NODE_PORT": NODE_PORT,
        "SHELFPHONIC_NODE_TOKEN": token,
        "SHELFPHONIC_NODES_FILE": nodes.as_posix(),
    }

    def compose(*args):
        files = ["docker-compose.yml", "docker-compose.nodes.yml", str(override)]
        command = ["docker", "compose", "-p", PROJECT, "--project-directory", str(ROOT)]
        for file in files:
            command += ["-f", file]
        subprocess.run([*command, *args], cwd=ROOT, env=environment, check=True)

    try:
        compose("up", "--detach", "--no-build", "--wait")
        print("ok: the server and the node are healthy")
        subprocess.run(
            ["docker", "run", "--rm", "--user", "0", "--volume", f"{PROJECT}_books:/books",
             "--entrypoint", "ffmpeg", IMAGE, "-v", "error", "-f", "lavfi", "-i",
             "sine=duration=20", "-metadata", "album=Alice", "/books/Alice.mp3"],
            check=True,
        )  # fmt: skip
        account = {"username": "admin", "password": PASSWORD}
        api("/setup", body=account)
        admin = api("/auth/login", body={**account, "token_delivery": "body"})["access_token"]
        api("/libraries", admin, {"name": "Books", "paths": ["/books"]})
        works = until("the scan", lambda: api("/works", admin)["items"])
        work = api(f"/works/{works[0]['id']}", admin)
        stream = f"{PRIMARY}/api/v1/files/{work['editions'][0]['files'][0]['id']}/stream"

        # Signed in as a browser is: only a cookie, which the node must never need.
        status, headers, content = call(f"{PRIMARY}/api/v1/auth/login", account)
        assert status == 200, content
        cookies = [value.split(";")[0] for value in headers.get_all("set-cookie")]
        cookie = {"cookie": "; ".join(cookies)}
        status, _, own = call(f"{stream}?direct=true", headers=cookie)
        assert status == 200 and own, status

        status, headers, _ = call(stream, headers=cookie)
        address = headers.get("location", "")
        assert status == 307 and address.startswith(f"{NODE}/media/"), f"{status} {address}"
        status, _, content = call(address)
        assert status == 200 and content == own, f"{status}, {len(content)} bytes"
        status, _, _ = call(address[:-1] + ("a" if address[-1] != "a" else "b"))
        assert status in (401, 403, 404), status
        print("ok: the node sends the same bytes, and refuses a changed address")

        compose("stop", "node")
        status, _, content = call(stream, headers=cookie)
        assert status == 200 and content == own, status
        print("ok: with the node stopped, the server sends the file itself")
    except BaseException:
        compose("logs", "--tail", "50")
        raise
    finally:
        compose("down", "--volumes")
