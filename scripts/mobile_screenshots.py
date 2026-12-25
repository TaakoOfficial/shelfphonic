#!/usr/bin/env python3
"""Drives the mobile app on an emulator or simulator against demo servers, and takes its picture.

Makes libraries of invented books (silence and tones, covers and pages drawn here), starts the
server built at target/debug on a free port, and runs the tests in mobile/integration_test, each
against a server of its own:

    screenshots  sign in, browse, listen, download, sign out; the pictures in the README
    reading      an EPUB, a PDF and a comic, online, downloaded and without a connection
    listening    a podcast from a feed served here, bookmarks, a playlist, the queue, a
                 series, converted audio and the Account settings

The app reaches the server through a forwarder here, which a test can cut, so that "offline"
is a real loss of the connection. A test also asks this script for each screenshot, so that it
shows the whole phone, status bar and all.
Needs ffmpeg, Pillow and Flutter; set FLUTTER to the flutter command if it is not on the PATH.

    cargo build --package shelfphonic-server
    python scripts/mobile_screenshots.py android           # a running emulator
    python scripts/mobile_screenshots.py ios               # boots an iPhone simulator
    python scripts/mobile_screenshots.py ios --only reading
    python scripts/mobile_screenshots.py seed              # only the demo server, to look at
"""

import argparse
import contextlib
import io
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
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from PIL import Image, ImageCms, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
# For accounts on a throwaway server on this computer.
PASSWORD = "correct horse battery"
USER = "sam"
TESTS = ("screenshots", "reading", "listening")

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


def audiobook(media, work, title, author, seconds, frequency, ending="m4b", series=None, chapters=0):
    """One short book: a tone, so that a phone has something to play."""
    folder = media / author / title
    folder.mkdir(parents=True)
    cover(folder / "cover.jpg", title, author, "#20343c", "#cfe3c2", "rings")
    tags = {"album": title, "artist": author, "genre": "Fiction", "description": "An invented book."}
    if series:
        tags["series"], tags["series-part"] = series
    metadata = ";FFMETADATA1\n" + "".join(f"{key}={value}\n" for key, value in tags.items())
    for number in range(chapters):
        start = seconds * 1000 * number // chapters
        end = seconds * 1000 * (number + 1) // chapters
        metadata += f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={end}\ntitle={CHAPTERS[number]}\n"
    description = work / "metadata.txt"
    description.write_text(metadata, encoding="utf-8")
    codec = ["-c:a", "libopus", "-b:a", "32k"] if ending == "opus" else ["-c:a", "aac", "-b:a", "32k"]
    ffmpeg(
        "-f", "lavfi", "-i", f"sine=frequency={frequency}:sample_rate=48000:duration={seconds}",
        "-f", "ffmetadata", "-i", str(description), "-map", "0:a", "-map_metadata", "1",
        "-map_chapters", "1", *codec, *(["-movflags", "+use_metadata_tags"] if ending == "m4b" else []),
        str(folder / f"{title}.{ending}"),
    )  # fmt: skip


def epub(path):
    """Three chapters of numbered paragraphs, so that a test can tell where the page is, with a
    picture at the start of the first."""
    chart = Image.new("RGB", (600, 400), "#ff7800")
    draw = ImageDraw.Draw(chart)
    draw.text((300, 340), "CHART OF THE SHOALS", font=serif(34), fill="#201000", anchor="mm")
    picture = io.BytesIO()
    chart.save(picture, "PNG")

    def page(title, body):
        return (
            '<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml" '
            f'xmlns:epub="http://www.idpf.org/2007/ops"><head><title>{title}</title></head>'
            f"<body>{body}</body></html>"
        )

    names = ["One", "Two", "Three"]
    with zipfile.ZipFile(path, "w") as book:
        book.writestr("mimetype", "application/epub+zip")
        book.writestr(
            "META-INF/container.xml",
            '<?xml version="1.0"?><container version="1.0" '
            'xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
            '<rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
            "</rootfiles></container>",
        )
        items = "".join(
            f'<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>' for i in (1, 2, 3)
        )
        book.writestr(
            "OEBPS/content.opf",
            '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" '
            'unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
            '<dc:identifier id="id">salt-almanac</dc:identifier><dc:title>The Salt Almanac</dc:title>'
            "<dc:creator>Orla Penn</dc:creator><dc:language>en</dc:language></metadata><manifest>"
            '<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>'
            f'{items}<item id="chart" href="chart.png" media-type="image/png"/></manifest>'
            '<spine><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/></spine></package>',
        )
        headings = "".join(f'<li><a href="c{i}.xhtml">Chapter {name}</a></li>' for i, name in enumerate(names, 1))
        book.writestr("OEBPS/nav.xhtml", page("Contents", f'<nav epub:type="toc"><ol>{headings}</ol></nav>'))
        for chapter, name in enumerate(names, 1):
            body = f"<h1>Chapter {name}</h1>"
            if chapter == 1:
                body += '<p><img src="chart.png" alt="Chart of the shoals"/></p>'
            body += "".join(
                f"<p>Tide note {chapter}.{number}: the water stood at the mark and the keeper wrote it down.</p>"
                for number in range(1, 41)
            )
            book.writestr(f"OEBPS/c{chapter}.xhtml", page(f"Chapter {name}", body))
        book.writestr("OEBPS/chart.png", picture.getvalue())


def pdf(path):
    """Four pages, each with a large block of one colour (reading_flow.dart)."""
    colours = ["0.878 0 0", "0 0.69 0", "0 0 0.878", "0.5 0.5 0"]
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R 5 0 R 7 0 R 9 0 R] /Count 4 >>",
    ]
    for number, colour in enumerate(colours):
        drawing = f"{colour} rg 56 96 500 600 re f".encode()
        objects.append(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents %d 0 R >>" % (4 + number * 2)
        )
        objects.append(b"<< /Length %d >>\nstream\n%s\nendstream" % (len(drawing), drawing))
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    table = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, table)
    path.write_bytes(out)


def comic(path):
    """Four pages, each of one colour (reading_flow.dart)."""
    with zipfile.ZipFile(path, "w") as book:
        for number, colour in enumerate(("#e600e6", "#f0dc00", "#00d2e6", "#30b030"), 1):
            page = Image.new("RGB", (800, 1200), colour)
            draw = ImageDraw.Draw(page)
            draw.rectangle((40, 40, 760, 1160), outline="#101010", width=12)
            draw.text((400, 600), str(number), font=serif(300), fill="#101010", anchor="mm")
            data = io.BytesIO()
            page.save(data, "PNG")
            book.writestr(f"{number}.png", data.getvalue())


EBOOKS = [
    ("The Salt Almanac", "Orla Penn", "epub", epub),
    ("Harbour Signals", "Bram Ito", "pdf", pdf),
    ("Gull and Crate", "Pim Arden", "cbz", comic),
]

# title, author, seconds, tone, ending, series and number, chapters (listening_flow.dart)
SHORT = [
    ("The Slow Ledger", "Wren Hollis", 600, 220, "m4b", None, 6),
    ("Heron Watch", "Wren Hollis", 20, 262, "m4b", None, 0),
    ("Plover Watch", "Wren Hollis", 20, 294, "m4b", None, 0),
    ("Gannet Hour", "Cass Morrow", 20, 330, "m4b", None, 0),
    ("Kittiwake Hour", "Cass Morrow", 20, 349, "m4b", None, 0),
    ("The First Beacon", "Teo Marsh", 20, 392, "m4b", ("Signal Fires", "1"), 0),
    ("The Second Beacon", "Teo Marsh", 60, 440, "m4b", ("Signal Fires", "2"), 0),
    ("The Tin Whistle", "Lark Penrose", 90, 494, "opus", None, 0),
]


def make_extras(media, work):
    """What the reading and listening tests use."""
    for title, author, ending, make in EBOOKS:
        folder = media / author / title
        folder.mkdir(parents=True)
        cover(folder / "cover.jpg", title, author, "#3b2f4a", "#e9dcc0", "bars")
        make(folder / f"{title}.{ending}")
    for title, author, seconds, frequency, ending, series, chapters in SHORT:
        audiobook(media, work, title, author, seconds, frequency, ending, series, chapters)


def make_feed(work, base):
    """A podcast of two invented episodes: the paths the camera's server answers."""
    art = work / "podcast.jpg"
    cover(art, "The Tidewatch Hour", "Harbour Radio", "#123026", "#f4d58d", "waves")
    files = {"/podcast.jpg": ("image/jpeg", art.read_bytes())}
    items = ""
    for number, (title, note) in enumerate(
        (("Lamps and Ledgers", "Notes on the lamps of Skerry Point."), ("The Chandler", "Notes on rope.")), 1
    ):
        sound = work / f"episode-{number}.mp3"
        ffmpeg("-f", "lavfi", "-i", f"sine=frequency={300 + number * 60}:duration=120", "-b:a", "64k", str(sound))
        data = sound.read_bytes()
        files[f"/episode-{number}.mp3"] = ("audio/mpeg", data)
        items += (
            f"<item><title>{title}</title><guid>tidewatch-{number}</guid>"
            f"<pubDate>Mon, 0{3 - number} Jun 2026 10:00:00 GMT</pubDate>"
            f"<itunes:duration>120</itunes:duration><description>{note}</description>"
            f'<enclosure url="{base}/episode-{number}.mp3" type="audio/mpeg" length="{len(data)}"/></item>'
        )
    feed = (
        '<?xml version="1.0" encoding="utf-8"?>'
        '<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>'
        "<title>The Tidewatch Hour</title><itunes:author>Harbour Radio</itunes:author>"
        f'<itunes:image href="{base}/podcast.jpg"/>{items}</channel></rss>'
    )
    files["/feed.xml"] = ("application/rss+xml", feed.encode())
    return files


def call(url, method, path, token=None, body=None):
    headers = {"content-type": "application/json"}
    if token:
        headers["authorization"] = f"Bearer {token}"
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(f"{url}/api/v1{path}", data=data, headers=headers, method=method)
    with urllib.request.urlopen(request, timeout=30) as response:
        answer = response.read()
    return json.loads(answer) if answer else None


def fill_server(url, media, demo, extras, feed):
    """An administrator, the library, a listener, and what the tests expect to find."""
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
    wanted = {book[0] for book in BOOKS} if demo else set()
    if extras:
        wanted |= {book[0] for book in EBOOKS} | {book[0] for book in SHORT}
    if set(works) != wanted or any(not work.get("cover") for work in works.values()):
        sys.exit(f"The server read the demo books differently: {list(works.values())}")
    if demo:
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
    if extras:
        for title, *_, series, _ in SHORT:
            if series and not works[title]["series"]:
                sys.exit(f"The series of {title} was not read: {works[title]}")
        added = call(url, "POST", "/podcasts", admin, {"feed_url": f"{feed}/feed.xml"})
        if added["episode_count"] != 2:
            sys.exit(f"The server read the podcast differently: {added}")


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


@contextlib.contextmanager
def demo_server(control, demo=True, extras=False):
    server = ROOT / "target" / "debug" / ("shelfphonic.exe" if os.name == "nt" else "shelfphonic")
    if not server.exists():
        sys.exit("Build the server first: cargo build --package shelfphonic-server")
    with tempfile.TemporaryDirectory(prefix="shelfphonic-screenshots-", ignore_cleanup_errors=True) as temporary:
        folder = Path(temporary).resolve()
        media = folder / "media"
        media.mkdir()
        if demo:
            make_library(media, folder)
        if extras:
            make_extras(media, folder)
            control.files = make_feed(folder, control.url)
        port = free_port()
        url = f"http://127.0.0.1:{port}"
        env = dict(os.environ, SHELFPHONIC_DATA_DIR=str(folder / "data"), SHELFPHONIC_LISTEN=f"127.0.0.1:{port}")
        if extras:
            # The podcast's feed is served here.
            env["SHELFPHONIC_PODCAST_ALLOW"] = "127.0.0.1"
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
                fill_server(url, media, demo, extras, control.url)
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
        # The emulator's setup app is prone to "isn't responding" boxes, which would cover
        # the app. It has nothing left to do once the phone has started.
        self.adb("shell", "pm", "disable-user", "--user", "0", "com.google.android.googlesdksetup", check=False)
        self.adb("shell", "am", "force-stop", "com.google.android.googlesdksetup", check=False)
        # Read when the screen's configuration next changes, so it is set before one does.
        self.adb("shell", "settings", "put", "global", "hide_error_dialogs", "1")
        self.adb("shell", "cmd", "uimode", "night", "no")
        self.adb("shell", "cmd", "uimode", "night", "yes")
        self.adb("shell", "am", "broadcast", "-a", "android.intent.action.CLOSE_SYSTEM_DIALOGS", check=False)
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

    def dismiss_dialogs(self):
        """Closes another app's "isn't responding" box, should one have come up anyway. Ours is
        left where it is: that would be a fault to see."""
        windows = self.adb("shell", "dumpsys", "window", "windows", check=False).decode(errors="replace")
        stuck = set(re.findall(r"Application (?:Not Responding|Error): ([\w.]+)", windows))
        stuck.discard("app.shelfphonic.mobile")
        for package in stuck:
            print(f"Closing the dialog about {package}", flush=True)
            self.adb("shell", "am", "force-stop", package, check=False)
        if stuck:
            time.sleep(1)

    def capture(self, path):
        self.dismiss_dialogs()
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


class Forwarder:
    """What the app takes for the server: it can lose the connection, and it notes what was
    asked."""

    def __init__(self):
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.target = None
        self.offline = False
        self.requests = []
        self.open = set()
        self.lock = threading.Lock()
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                client, _ = self.listener.accept()
            except OSError:
                return
            with self.lock:
                if self.offline or self.target is None:
                    client.close()
                    continue
                try:
                    server = socket.create_connection(("127.0.0.1", self.target), timeout=10)
                except OSError:
                    client.close()
                    continue
                server.settimeout(None)
                self.open |= {client, server}
            threading.Thread(target=self.pump, args=(client, server, True), daemon=True).start()
            threading.Thread(target=self.pump, args=(server, client, False), daemon=True).start()

    def pump(self, source, sink, asking):
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                if asking:
                    for method, path in re.findall(rb"(GET|HEAD|PUT|POST|PATCH|DELETE) (/api/[^ ?]+)", data):
                        self.requests.append(f"{method.decode()} {path.decode()}")
                sink.sendall(data)
        for end in (source, sink):
            self.drop(end)

    def drop(self, end):
        with contextlib.suppress(OSError):
            end.shutdown(socket.SHUT_RDWR)
        end.close()
        with self.lock:
            self.open.discard(end)

    def cut(self, offline):
        with self.lock:
            self.offline = offline
            ends = list(self.open) if offline else []
        for end in ends:
            self.drop(end)

    def close(self):
        self.cut(True)
        self.listener.close()


def share_of(path, colour):
    """How much of a screenshot is about this colour, from 0 to 1."""
    image = Image.open(path)
    profile = image.info.get("icc_profile")
    image = image.convert("RGB")
    if profile:
        # An iPhone's screenshots are in its screen's wider colours.
        image = ImageCms.profileToProfile(
            image, ImageCms.ImageCmsProfile(io.BytesIO(profile)), ImageCms.createProfile("sRGB")
        )
    small = image.resize((200, 400), Image.Resampling.NEAREST)
    wanted = tuple(bytes.fromhex(colour))
    pixels = small.tobytes()
    close = sum(
        all(abs(pixels[i + c] - wanted[c]) <= 60 for c in range(3)) for i in range(0, len(pixels), 3)
    )
    return close / (len(pixels) // 3)


@contextlib.contextmanager
def camera(phone, out):
    """What a test asks of this computer: a picture of the phone, a look at its colours, the
    connection cut and restored, and what was asked of the server. Also serves the podcast."""
    forwarder = Forwarder()

    class Camera(BaseHTTPRequestHandler):
        def reply(self, status, body=b"", kind="text/plain", headers=()):
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def do_GET(self):
            found = self.server.files.get(self.path)
            if not found:
                return self.reply(404)
            kind, data = found
            # An iPhone plays nothing it can't ask for a part of.
            asked = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
            if not asked or int(asked[1]) >= len(data):
                return self.reply(200, data, kind, [("Accept-Ranges", "bytes")])
            start = int(asked[1])
            end = min(int(asked[2] or len(data) - 1), len(data) - 1)
            part = ("Content-Range", f"bytes {start}-{end}/{len(data)}")
            self.reply(206, data[start : end + 1], kind, [("Accept-Ranges", "bytes"), part])

        do_HEAD = do_GET

        def do_POST(self):
            self.server.contacted = True
            what = self.path.removeprefix("/").split("/")
            try:
                match what:
                    case ["offline" | "online" as state]:
                        forwarder.cut(state == "offline")
                        self.reply(204)
                    case ["forget"]:
                        forwarder.requests.clear()
                        self.reply(204)
                    case ["requests"]:
                        self.reply(200, json.dumps(forwarder.requests).encode(), "application/json")
                    case ["pixels", name, colour] if re.fullmatch(r"[a-z0-9-]+", name):
                        phone.capture(out / f"{name}.png")
                        self.reply(200, str(share_of(out / f"{name}.png", colour)).encode())
                    case [name] if re.fullmatch(r"[a-z0-9-]+", name):
                        phone.capture(out / f"{name}.png")
                        print(f"Screenshot: {name}", flush=True)
                        self.reply(204)
                    case _:
                        self.reply(404)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                print(f"{self.path} failed: {error}", file=sys.stderr, flush=True)
                self.reply(500)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Camera)
    server.files = {}
    server.contacted = False
    server.url = f"http://127.0.0.1:{server.server_address[1]}"
    server.forwarder = forwarder
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server
    finally:
        server.shutdown()
        forwarder.close()


def run_test(name, flutter, phone, out, control, port):
    """One test file against a server of its own. Returns its exit code."""
    control.forwarder.target = port
    control.forwarder.cut(False)
    command = [
        flutter, "test", f"integration_test/{name}_test.dart", "-d", phone.device,
        f"--dart-define=SHELFPHONIC_URL=http://{phone.host}:{control.forwarder.port}",
        f"--dart-define=DIRECT_URL=http://{phone.host}:{port}",
        f"--dart-define=CAMERA_URL=http://{phone.host}:{control.server_address[1]}",
        f"--dart-define=DEMO_USER={USER}",
        f"--dart-define=DEMO_PASSWORD={PASSWORD}",
    ]  # fmt: skip
    if phone.host == Ios.host:
        command.append("--verbose")
    # On a simulator that has just started, `flutter test` can miss the line in which the app
    # says where to reach it, and then waits for ever. Only a run whose app never asked for
    # anything is started again: a test that got going is judged by its first attempt.
    for attempt in (1, 2):
        control.contacted = False
        try:
            return subprocess.run(command, cwd=ROOT / "mobile", timeout=1500, check=False).returncode
        except subprocess.TimeoutExpired:
            # What the phone shows and what the app said, to tell where it stopped.
            print(f"The {name} test did not finish in time.", file=sys.stderr, flush=True)
            phone.capture(out / f"hang-{name}.png")
            print(phone.log()[-30000:], file=sys.stderr, flush=True)
            if control.contacted or attempt == 2:
                break
            print(f"The {name} test never started; starting it once more.", file=sys.stderr, flush=True)
    return 1


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("platform", choices=("android", "ios", "seed"))
    parser.add_argument("--device", help="the adb serial or simulator identifier")
    parser.add_argument("--only", choices=TESTS, action="append", help="run one of the tests")
    parser.add_argument("--out", type=Path, default=ROOT / "mobile" / "build" / "screenshots")
    args = parser.parse_args()

    if args.platform == "seed":
        with camera(None, args.out) as control, demo_server(control, extras=True) as port:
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

    failed = []
    with camera(phone, out) as control:
        for name in args.only or TESTS:
            print(f"== {name}", flush=True)
            demo = name == "screenshots"
            with demo_server(control, demo=demo, extras=not demo) as port:
                if run_test(name, flutter, phone, out, control, port) != 0:
                    failed.append(name)
    if failed:
        print(f"Failed: {', '.join(failed)}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
