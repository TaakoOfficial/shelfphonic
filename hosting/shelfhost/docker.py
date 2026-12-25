"""Runs the docker command against one node."""

import os
import subprocess

from . import HostingError

# For copying volumes and reading network settings. Any image with tar would do.
HELPER_IMAGE = "alpine:3"


class Docker:
    def __init__(self, context=""):
        self.base = ["docker"] + (["--context", context] if context else [])

    def run(self, *args, env=None, check=True, timeout=600):
        try:
            done = subprocess.run(
                [*self.base, *args],
                env={**os.environ, **(env or {})},
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=timeout,
            )
        except FileNotFoundError:
            raise HostingError("The docker command was not found.", "docker") from None
        except subprocess.TimeoutExpired:
            raise HostingError(f"docker {args[0]} took too long.", "docker") from None
        if check and done.returncode != 0:
            # The environment holds tokens; docker's own words do not.
            tail = "\n".join(done.stderr.strip().splitlines()[-5:])
            raise HostingError(f"docker {args[0]} failed: {tail}", "docker")
        return done

    def succeeds(self, *args):
        return self.run(*args, check=False).returncode == 0

    def popen(self, *args, **pipes):
        return subprocess.Popen([*self.base, *args], **pipes)


def pipe(source, source_args, target, target_args):
    """Sends what one docker command writes into another, without keeping it here."""
    writer = source.popen(*source_args, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    reader = target.popen(*target_args, stdin=writer.stdout, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    writer.stdout.close()
    _, read_error = reader.communicate()
    write_error = writer.stderr.read()
    writer.stderr.close()
    writer.wait()
    if writer.returncode != 0 or reader.returncode != 0:
        said = (write_error + read_error).decode("utf-8", "replace").strip().splitlines()
        raise HostingError("Copying between nodes failed: " + " ".join(said[-3:]), "docker")
