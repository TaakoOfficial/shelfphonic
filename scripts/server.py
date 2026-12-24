"""Runs the container image for the scripts beside this file. Needs only Docker and Python."""

import json
import subprocess
import time
import urllib.error
import urllib.request
import uuid

PORT = 14285
PASSWORD = "correct horse battery"


def docker(*args, check=True):
    result = subprocess.run(["docker", *args], capture_output=True, text=True, encoding="utf-8")
    if check and result.returncode:
        raise SystemExit(f"docker {args[0]} failed: {result.stderr.strip()}")
    return result.stdout.strip()


class Server:
    """One container with its own data and book volumes, removed at the end."""

    def __init__(self, image):
        self.image = image
        self.name = f"shelfphonic-test-{uuid.uuid4().hex[:8]}"
        self.token = None
        # The same restrictions as docker-compose.yml.
        self.options = [
            "--read-only", "--tmpfs", "/tmp", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true",
            "-v", f"{self.name}-data:/data",
        ]  # fmt: skip

    def __enter__(self):
        return self

    def __exit__(self, *_):
        docker("rm", "--force", "--volumes", self.name, check=False)
        docker("volume", "rm", f"{self.name}-data", f"{self.name}-books", check=False)

    def books(self, script):
        """Fills the book volume by running a shell script in it."""
        docker(
            "run", "--rm", "--user", "0", "--entrypoint", "sh", "-w", "/books",
            "-v", f"{self.name}-books:/books", self.image, "-ec", script,
        )  # fmt: skip

    def start(self):
        docker(
            "run", "--detach", "--name", self.name, "-p", f"127.0.0.1:{PORT}:8484",
            "-v", f"{self.name}-books:/books:ro", "-e", "SHELFPHONIC_MEDIA_ROOTS=/books",
            *self.options, self.image,
        )  # fmt: skip
        self.wait_ready()

    def log(self):
        """What the server has written, to either stream."""
        result = subprocess.run(
            ["docker", "logs", self.name], capture_output=True, text=True, encoding="utf-8"
        )
        return result.stdout + result.stderr

    def command(self, *args):
        """Runs a one-off command against the data of the stopped server."""
        return docker("run", "--rm", *self.options, self.image, *args)

    def wait_ready(self):
        for _ in range(150):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health/ready", timeout=2).close()
                return
            except (urllib.error.URLError, ConnectionError, TimeoutError):
                time.sleep(0.2)
        raise SystemExit(f"not ready:\n{docker('logs', self.name, check=False)}")

    def call(self, method, path, body=None):
        request = urllib.request.Request(f"http://127.0.0.1:{PORT}/api/v1{path}", method=method)
        if body is not None:
            request.data = json.dumps(body).encode()
            request.add_header("content-type", "application/json")
        if self.token:
            request.add_header("authorization", f"Bearer {self.token}")
        with urllib.request.urlopen(request, timeout=30) as response:
            text = response.read()
        return json.loads(text) if text else None

    def sign_in(self, path="/auth/login"):
        body = {"username": "admin", "password": PASSWORD}
        self.token = self.call("POST", path, body)["access_token"]

    def scan_books(self):
        """Adds the book volume as a library. Returns the finished job."""
        self.call("POST", "/libraries", {"name": "Books", "paths": ["/books"]})
        return self.wait_scan()

    def wait_scan(self, expected="completed"):
        signed_in = time.monotonic()
        while True:
            job = self.call("GET", "/jobs")[0]
            if job["state"] not in ("queued", "running"):
                assert job["state"] == expected, job
                return job
            if time.monotonic() - signed_in > 600:
                self.sign_in()
                signed_in = time.monotonic()
            time.sleep(0.25)

    def memory_mb(self):
        """Resident memory now, and the most there has been."""
        status = docker("exec", self.name, "cat", "/proc/1/status")
        fields = dict(line.split(":", 1) for line in status.splitlines())
        return tuple(int(fields[key].split()[0]) / 1024 for key in ("VmRSS", "VmHWM"))
