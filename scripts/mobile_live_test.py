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
import zipfile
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


def ebooks(folder):
    """An EPUB with a picture, a comic of three pages and a PDF."""
    folder.mkdir()
    picture = folder.parent / "picture.png"
    ffmpeg("-f", "lavfi", "-i", "color=c=navy:s=100x150", "-frames:v", "1", str(picture))

    container = (
        '<?xml version="1.0"?><container version="1.0" '
        'xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
        '<rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
        "</rootfiles></container>"
    )
    package = (
        '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" '
        'unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        '<dc:identifier id="id">live</dc:identifier><dc:title>Paper Road</dc:title>'
        "<dc:creator>Cy Scribe</dc:creator><dc:language>en</dc:language></metadata><manifest>"
        '<item id="one" href="one.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="two" href="two.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="art" href="art.png" media-type="image/png"/>'
        '</manifest><spine><itemref idref="one"/><itemref idref="two"/></spine></package>'
    )
    page = (
        '<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>{0}</title></head>'
        '<body><h1>{0}</h1><p>The road went on.</p><img src="art.png" alt="Road"/></body></html>'
    )
    epub = folder / "Cy Scribe" / "Paper Road"
    epub.mkdir(parents=True)
    with zipfile.ZipFile(epub / "Paper Road.epub", "w") as book:
        book.writestr("mimetype", "application/epub+zip")
        book.writestr("META-INF/container.xml", container)
        book.writestr("OEBPS/content.opf", package)
        book.writestr("OEBPS/one.xhtml", page.format("First"))
        book.writestr("OEBPS/two.xhtml", page.format("Second"))
        book.write(picture, "OEBPS/art.png")

    comic = folder / "Di Artist" / "Panels"
    comic.mkdir(parents=True)
    with zipfile.ZipFile(comic / "Panels.cbz", "w") as book:
        for number in (1, 2, 3):
            book.write(picture, f"{number}.png")

    pdf = folder / "Ed Printer" / "Leaflet"
    pdf.mkdir(parents=True)
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    table = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, table)
    (pdf / "Leaflet.pdf").write_bytes(out)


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
        ebooks(folder / "ebooks")
        port = free_port()
        url = f"http://127.0.0.1:{port}"
        env = dict(
            os.environ,
            SHELFPHONIC_DATA_DIR=str(folder / "data"),
            SHELFPHONIC_LISTEN=f"127.0.0.1:{port}",
            # The test serves a podcast feed of its own.
            SHELFPHONIC_PODCAST_ALLOW="127.0.0.1",
        )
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
                    env=dict(
                        os.environ,
                        SHELFPHONIC_LIVE_URL=url,
                        SHELFPHONIC_LIVE_MEDIA=str(media),
                        SHELFPHONIC_LIVE_EBOOKS=str(folder / "ebooks"),
                    ),
                )
            finally:
                running.terminate()
                running.wait(timeout=30)
        return result.returncode


if __name__ == "__main__":
    sys.exit(main())
