#!/usr/bin/env python3
"""Runs the mobile app's tests against a real server.

Starts the server built at target/debug on a free port, with empty data and generated books,
and runs mobile/test/live_test.dart against it. Needs ffmpeg and Flutter; set FLUTTER to
the flutter command if it is not on the PATH.

    cargo build --package shelfphonic-server
    python scripts/mobile_live_test.py
"""

import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *args], check=True)


def tone(seconds, frequency):
    return ["-f", "lavfi", "-i", f"sine=frequency={frequency}:duration={seconds}"]


def books(media):
    """A book in two MP3 files with a cover, and one M4B with chapters."""
    road = media / "Ann Author" / "The Long Road"
    road.mkdir(parents=True)
    for number, frequency in ((1, 300), (2, 400)):
        ffmpeg(*tone(60, frequency), "-b:a", "64k", str(road / f"0{number}.mp3"))
    ffmpeg("-f", "lavfi", "-i", "color=c=teal:s=300x300", "-frames:v", "1", str(road / "cover.jpg"))

    night = media / "Ben Writer" / "Night Train"
    night.mkdir(parents=True)
    chapters = media.parent / "chapters.txt"
    chapters.write_text(
        ";FFMETADATA1\n"
        "[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=30000\ntitle=Departure\n"
        "[CHAPTER]\nTIMEBASE=1/1000\nSTART=30000\nEND=90000\ntitle=Arrival\n",
        encoding="utf-8",
    )
    ffmpeg(*tone(90, 500), "-i", str(chapters), "-map_metadata", "1", "-c:a", "aac", str(night / "Night Train.m4b"))


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def main():
    server = ROOT / "target" / "debug" / ("shelfphonic.exe" if os.name == "nt" else "shelfphonic")
    if not server.exists():
        sys.exit("Build the server first: cargo build --package shelfphonic-server")
    flutter = os.environ.get("FLUTTER") or shutil.which("flutter")
    if not flutter:
        sys.exit("Flutter is not on the PATH; set FLUTTER to the flutter command.")

    with tempfile.TemporaryDirectory(prefix="shelfphonic-mobile-", ignore_cleanup_errors=True) as temporary:
        folder = Path(temporary)
        media = folder / "media"
        books(media)
        port = free_port()
        url = f"http://127.0.0.1:{port}"
        env = dict(os.environ, SHELFPHONIC_DATA_DIR=str(folder / "data"), SHELFPHONIC_LISTEN=f"127.0.0.1:{port}")
        with open(folder / "server.log", "w", encoding="utf-8") as log:
            running = subprocess.Popen([str(server)], env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                for _ in range(200):
                    try:
                        urllib.request.urlopen(f"{url}/api/v1/setup", timeout=1).close()
                        break
                    except OSError:
                        time.sleep(0.1)
                else:
                    sys.exit("The server did not start:\n" + (folder / "server.log").read_text(encoding="utf-8"))
                result = subprocess.run(
                    [flutter, "test", "test/live_test.dart"],
                    cwd=ROOT / "mobile",
                    env=dict(os.environ, SHELFPHONIC_LIVE_URL=url, SHELFPHONIC_LIVE_MEDIA=str(media)),
                )
            finally:
                running.terminate()
                running.wait(timeout=30)
        return result.returncode


if __name__ == "__main__":
    sys.exit(main())
