#!/usr/bin/env python3
"""Drives the mobile app on an emulator or simulator against a demo server, and takes its picture.

Makes a library of invented books (silent audio, covers drawn here), starts the server built at
target/debug on a free port, and runs mobile/integration_test/screenshots_test.dart. The test
asks this script for each screenshot, so that it shows the whole phone, status bar and all.
Needs ffmpeg, Pillow and Flutter; set FLUTTER to the flutter command if it is not on the PATH.

    cargo build --package shelfphonic-server
    python scripts/mobile_screenshots.py android           # a running emulator
    python scripts/mobile_screenshots.py ios               # boots an iPhone simulator
    python scripts/mobile_screenshots.py seed              # only the demo server, to look at
"""

import argparse
import contextlib
import json
import os
import random
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
# For accounts on a throwaway server on this computer.
PASSWORD = "correct horse battery"
USER = "sam"

# Invented, as in the README's screenshots of the web app.
# title, author, narrator, series and number, minutes, paper, ink, art
BOOKS = [
    ("The Lantern Coast", "Mara Ellison", "Idris Vale", ("Tidewater", "1"), 372, "#14304a", "#f2b84b", "sun"),
    ("A Harbour of Glass", "Mara Ellison", "Idris Vale", ("Tidewater", "2"), 401, "#0f4a48", "#eadfc4", "waves"),
    ("The Drowned Bell", "Mara Ellison", "Idris Vale", ("Tidewater", "3"), 356, "#2d2452", "#8fd3d6", "rings"),
    ("Night Ferry to Aulis", "Tomas Reyl", "June Ashby", None, 298, "#0c1d30", "#6ea8ee", "waves"),
    ("Orchard Hours", "Julian Okafor", "Julian Okafor", None, 244, "#6b2e20", "#f5d8a8", "dots"),
    ("Quiet Machines", "Julian Okafor", "Ren Castell", None, 319, "#3a3f47", "#b7f0e6", "bars"),
    ("The Paper Observatory", "Ines Carvalho", "June Ashby", None, 333, "#f0e2c4", "#7a2e4e", "sun"),
    ("Field Notes on Moss", "Ada Winters", "Ada Winters", None, 187, "#2f4a2a", "#d8ecaa", "dots"),
    ("The Cartographer's Winter", "Henrik Sable", "Ren Castell", None, 415, "#dfe6ea", "#23445a", "peaks"),
    ("Salt Road Recipes", "Nadia Benali", "Nadia Benali", None, 162, "#8d3b2f", "#f6c66f", "peaks"),
]

CHAPTERS = [
    "The Keeper's Daughter",
    "Low Water",
    "A Letter Without a Stamp",
    "The Chart Room",
    "Signals",
    "What the Pilot Knew",
    "Fog on the Bar",
    "The Long Watch",
    "North Light",
    "Harbour at Last",
]

DESCRIPTIONS = {
    "The Lantern Coast": "When the oldest lighthouse on the coast goes dark for one night, the keeper's "
    "daughter sets out to learn who put it out, and why nobody in the harbour will say.",
    "Night Ferry to Aulis": "Nine passengers, one crossing and a manifest that lists ten names.",
}

# Where the listener is in some of them: title, share of the book, and how long ago in seconds.
PROGRESS = [("The Lantern Coast", 0.39, 60), ("Night Ferry to Aulis", 0.7, 7200), ("Orchard Hours", 0.23, 90000)]


def serif(size):
    for name in (
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
        "/System/Library/Fonts/Supplemental/Georgia Bold.ttf",
        "C:/Windows/Fonts/georgiab.ttf",
    ):
        if Path(name).exists():
            return ImageFont.truetype(name, size)
    return ImageFont.load_default(size)


def cover(path, title, author, paper, ink, art):
    """Draws a square cover, at twice its size for smooth edges."""
    image = Image.new("RGB", (1200, 1200), paper)
    draw = ImageDraw.Draw(image)

    lines, font = [], serif(120)
    for word in title.split():
        if lines and draw.textlength(f"{lines[-1]} {word}", font=font) <= 1040:
            lines[-1] += f" {word}"
        else:
            lines.append(word)
    for number, line in enumerate(lines):
        draw.text((600, 170 + number * 145), line, font=font, fill=ink, anchor="mm")
    draw.text((600, 1100), author.upper(), font=serif(52), fill=ink, anchor="mm")

    if art == "sun":
        draw.ellipse((400, 540, 800, 940), fill=ink)
        for y in range(780, 920, 34):
            draw.rectangle((150, y, 1050, y + 14), fill=ink)
    elif art == "waves":
        for row in range(5):
            y = 580 + row * 80
            for x in range(180, 1020, 140):
                draw.arc((x, y, x + 70, y + 50), 180, 360, fill=ink, width=14)
                draw.arc((x + 70, y, x + 140, y + 50), 0, 180, fill=ink, width=14)
    elif art == "rings":
        for radius in range(40, 260, 62):
            draw.ellipse((600 - radius, 730 - radius, 600 + radius, 730 + radius), outline=ink, width=14)
    elif art == "dots":
        chance = random.Random(title)
        for _ in range(45):
            x, y, r = chance.randint(200, 1000), chance.randint(560, 900), chance.randint(12, 45)
            draw.ellipse((x - r, y - r, x + r, y + r), fill=ink)
    elif art == "bars":
        for i, height in enumerate((220, 260, 310, 230, 320, 240, 210, 250, 330)):
            draw.rectangle((180 + i * 98, 930 - height, 240 + i * 98, 930), fill=ink)
    else:
        draw.line((180, 900, 420, 620, 560, 770, 780, 540, 1020, 900), fill=ink, width=14, joint="curve")
        draw.line((180, 920, 1020, 920), fill=ink, width=14)

    image.resize((600, 600), Image.Resampling.LANCZOS).save(path, quality=92)


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-loglevel", "error", "-nostdin", "-y", *args], check=True)


def make_library(media, work):
    """One folder for each book: a silent M4B with chapters, and its cover."""
    silence = work / "silence.m4a"
    longest = max(book[4] for book in BOOKS) * 60
    ffmpeg("-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", str(longest), "-c:a", "aac", str(silence))

    for title, author, narrator, series, minutes, paper, ink, art in BOOKS:
        folder = media / author / title
        folder.mkdir(parents=True)
        cover(folder / "cover.jpg", title, author, paper, ink, art)

        length = minutes * 60_000
        tags = {
            "album": title,
            "artist": author,
            "composer": narrator,
            "genre": "Fiction",
            "description": DESCRIPTIONS.get(title, f"An invented book by {author}, for demonstration."),
        }
        if series:
            tags["series"], tags["series-part"] = series
        metadata = ";FFMETADATA1\n" + "".join(f"{key}={value}\n" for key, value in tags.items())
        # Chapters of uneven length, the same on every run.
        chance = random.Random(title)
        weights = [chance.uniform(0.7, 1.3) for _ in CHAPTERS]
        start = 0.0
        for chapter, weight in zip(CHAPTERS, weights):
            end = start + length * weight / sum(weights)
            metadata += f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={round(start)}\nEND={round(end)}\ntitle={chapter}\n"
            start = end
        description = work / "metadata.txt"
        description.write_text(metadata, encoding="utf-8")
        ffmpeg(
            "-t", str(minutes * 60), "-i", str(silence), "-f", "ffmetadata", "-i", str(description),
            "-map", "0:a", "-map_metadata", "1", "-map_chapters", "1",
            "-c", "copy", "-movflags", "+use_metadata_tags", str(folder / f"{title}.m4b"),
        )  # fmt: skip
    silence.unlink()


def call(url, method, path, token=None, body=None):
    headers = {"content-type": "application/json"}
    if token:
        headers["authorization"] = f"Bearer {token}"
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(f"{url}/api/v1{path}", data=data, headers=headers, method=method)
    with urllib.request.urlopen(request, timeout=30) as response:
        answer = response.read()
    return json.loads(answer) if answer else None


def fill_server(url, media):
    """An administrator, the library, and a listener who is part way through a few books."""
    admin = call(url, "POST", "/setup", body={"username": "admin", "password": PASSWORD})["access_token"]
    call(url, "POST", "/libraries", admin, {"name": "Bookshelf", "paths": [str(media)]})
    for _ in range(600):
        jobs = call(url, "GET", "/jobs", admin)
        if jobs and jobs[0]["state"] == "completed":
            break
        time.sleep(0.2)
    else:
        sys.exit(f"The scan did not finish: {jobs}")
    call(
        url, "POST", "/users", admin,
        {"username": USER, "password": PASSWORD, "role": "user", "can_download": True,
         "can_edit": False, "all_libraries": True},
    )  # fmt: skip
    token = call(url, "POST", "/auth/login", body={"username": USER, "password": PASSWORD})["access_token"]

    works = {work["title"]: work for work in call(url, "GET", "/works?page_size=100", token)["items"]}
    wanted = {book[0] for book in BOOKS}
    if set(works) != wanted or any(not work.get("cover") for work in works.values()):
        sys.exit(f"The server read the demo books differently: {list(works.values())}")
    for title, share, ago in PROGRESS:
        detail = call(url, "GET", f"/works/{works[title]['id']}", token)
        edition = detail["editions"][0]
        if len(edition["chapters"]) != len(CHAPTERS) or not edition["narrators"]:
            sys.exit(f"Chapters or narrator of {title} were not read: {edition}")
        length = sum(file["duration_ms"] for file in edition["files"])
        call(
            url, "PUT", f"/editions/{edition['id']}/progress", token,
            {"position_ms": int(length * share), "age_ms": ago * 1000},
        )  # fmt: skip


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


@contextlib.contextmanager
def demo_server():
    server = ROOT / "target" / "debug" / ("shelfphonic.exe" if os.name == "nt" else "shelfphonic")
    if not server.exists():
        sys.exit("Build the server first: cargo build --package shelfphonic-server")
    with tempfile.TemporaryDirectory(prefix="shelfphonic-screenshots-", ignore_cleanup_errors=True) as temporary:
        folder = Path(temporary).resolve()
        media = folder / "media"
        make_library(media, folder)
        port = free_port()
        url = f"http://127.0.0.1:{port}"
        env = dict(os.environ, SHELFPHONIC_DATA_DIR=str(folder / "data"), SHELFPHONIC_LISTEN=f"127.0.0.1:{port}")
        log_path = folder / "server.log"
        with open(log_path, "w", encoding="utf-8") as log:
            running = subprocess.Popen([str(server)], env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                for _ in range(300):
                    try:
                        call(url, "GET", "/setup")
                        break
                    except OSError:
                        time.sleep(0.1)
                else:
                    sys.exit("The server did not start.")
                fill_server(url, media)
                yield port
            except BaseException:
                print(log_path.read_text(encoding="utf-8", errors="replace")[-20000:], file=sys.stderr)
                raise
            finally:
                running.terminate()
                running.wait(timeout=30)


def run(*command, check=True):
    return subprocess.run(command, check=check, capture_output=True, timeout=600).stdout


class Android:
    # The emulator's name for this computer's loopback.
    host = "10.0.2.2"

    def __init__(self, device):
        self.device = device or "emulator-5554"

    def adb(self, *args, check=True):
        return run("adb", "-s", self.device, *args, check=check)

    def prepare(self):
        """Dark, like the web screenshots, with a tidy status bar."""
        self.adb("shell", "cmd", "uimode", "night", "yes")
        # A slow emulator's "isn't responding" boxes would cover the app.
        self.adb("shell", "settings", "put", "global", "hide_error_dialogs", "1")
        self.adb("shell", "cmd", "overlay", "enable", "com.android.internal.systemui.navbar.gestural", check=False)
        self.adb("shell", "settings", "put", "global", "sysui_demo_allowed", "1")
        for command in (
            "enter",
            "clock -e hhmm 0941",
            "battery -e level 100 -e plugged false",
            "network -e wifi show -e level 4 -e fully true",
            "network -e mobile show -e level 4 -e datatype none -e fully true",
            "notifications -e visible false",
        ):
            self.adb("shell", f"am broadcast -a com.android.systemui.demo -e command {command}")

    def capture(self, path):
        path.write_bytes(self.adb("exec-out", "screencap", "-p"))

    def log(self):
        return self.adb("logcat", "-d", "-s", "flutter", check=False).decode(errors="replace")


class Ios:
    host = "127.0.0.1"

    def __init__(self, device):
        self.device = device or self.newest_iphone()

    @staticmethod
    def newest_iphone():
        listed = json.loads(run("xcrun", "simctl", "list", "devices", "available", "--json"))["devices"]
        phones = []
        for runtime, devices in listed.items():
            if match := re.search(r"SimRuntime\.iOS-([\d-]+)$", runtime):
                version = tuple(int(part) for part in match[1].split("-"))
                for device in devices:
                    if name := re.fullmatch(r"iPhone (\d+)( Pro)?", device["name"]):
                        phones.append((version, int(name[1]), bool(name[2]), device["udid"]))
        if not phones:
            sys.exit(f"There is no iPhone simulator: {listed}")
        return max(phones)[3]

    def simctl(self, *args):
        return run("xcrun", "simctl", *args)

    def prepare(self):
        self.simctl("bootstatus", self.device, "-b")
        self.simctl("ui", self.device, "appearance", "dark")
        self.simctl(
            "status_bar", self.device, "override", "--time", "9:41", "--batteryState", "discharging",
            "--batteryLevel", "100", "--dataNetwork", "wifi", "--wifiMode", "active", "--wifiBars", "3",
            "--cellularMode", "active", "--cellularBars", "4",
        )  # fmt: skip

    def capture(self, path):
        self.simctl("io", self.device, "screenshot", "--type=png", str(path))

    def log(self):
        return self.simctl(
            "spawn", self.device, "log", "show", "--last", "25m", "--style", "compact",
            "--predicate", 'process == "Runner"',
        ).decode(errors="replace")  # fmt: skip


@contextlib.contextmanager
def camera(phone, out):
    """Takes a picture when the app's test asks, and answers once it has."""

    class Camera(BaseHTTPRequestHandler):
        def do_POST(self):
            name = self.path.removeprefix("/")
            status = 404
            if re.fullmatch(r"[a-z0-9-]+", name):
                try:
                    phone.capture(out / f"{name}.png")
                    status = 204
                    print(f"Screenshot: {name}", flush=True)
                except (OSError, subprocess.SubprocessError) as error:
                    print(f"Screenshot {name} failed: {error}", file=sys.stderr, flush=True)
                    status = 500
            self.send_response(status)
            self.end_headers()

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Camera)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("platform", choices=("android", "ios", "seed"))
    parser.add_argument("--device", help="the adb serial or simulator identifier")
    parser.add_argument("--out", type=Path, default=ROOT / "mobile" / "build" / "screenshots")
    args = parser.parse_args()

    if args.platform == "seed":
        with demo_server() as port:
            print(f"http://127.0.0.1:{port} has the demo library; sign in as {USER} / {PASSWORD}.")
            print("Press Ctrl+C to stop.", flush=True)
            with contextlib.suppress(KeyboardInterrupt):
                while True:
                    time.sleep(1)
        return 0

    flutter = os.environ.get("FLUTTER") or shutil.which("flutter")
    if not flutter:
        sys.exit("Flutter is not on the PATH; set FLUTTER to the flutter command.")
    phone = Android(args.device) if args.platform == "android" else Ios(args.device)
    phone.prepare()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)

    with demo_server() as port, camera(phone, out) as shutter:
        command = [
            flutter, "test", "integration_test/screenshots_test.dart", "-d", phone.device,
            f"--dart-define=SHELFPHONIC_URL=http://{phone.host}:{port}",
            f"--dart-define=CAMERA_URL=http://{phone.host}:{shutter}",
            f"--dart-define=DEMO_USER={USER}",
            f"--dart-define=DEMO_PASSWORD={PASSWORD}",
        ]  # fmt: skip
        if args.platform == "ios":
            command.append("--verbose")
        try:
            return subprocess.run(command, cwd=ROOT / "mobile", timeout=1500).returncode
        except subprocess.TimeoutExpired:
            # What the phone shows and what the app said, to tell where it stopped.
            print("The test did not finish in time.", file=sys.stderr, flush=True)
            phone.capture(out / "hang.png")
            print(phone.log()[-30000:], file=sys.stderr, flush=True)
            return 1


if __name__ == "__main__":
    sys.exit(main())
