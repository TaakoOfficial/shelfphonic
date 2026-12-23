"""Measures a built image: python scripts/benchmark.py IMAGE [BOOKS]

Creates BOOKS (100,000 by default) one-line PDFs by 5,000 authors, scans them, then
times requests one after another. PDFs carry no tags, so this measures walking folders and
filling the database, not reading media.
"""

import statistics
import sys
import time

from server import Server, docker

BOOKS = int(sys.argv[2]) if len(sys.argv) > 2 else 100_000
WORDS = (
    "amber ash autumn bell birch bone bridge candle cedar chapel circle city cloud copper "
    "crown dawn desert dream dust echo ember empire falcon fever field fire forest garden "
    "ghost glass harbor hollow house hunter iron island ivory journey key kingdom lake "
    "lantern letter light machine map marble mirror moon morning mountain night north ocean "
    "orchard paper pearl prince queen rain raven river road rose salt sea secret shadow ship "
    "silence silver sister sky snow song spring star stone storm summer sun thorn thread tide "
    "time tower valley violet voice water west whisper wild wind winter witch wolf"
).split()
FILL = """
awk -v books=%d -v words='%s' 'BEGIN {
  n = split(words, w, " "); srand(7); authors = 5000
  for (i = 0; i < books; i++) {
    a = i %% authors
    if (i < authors) { folder[a] = w[int(rand()*n)+1] " " w[int(rand()*n)+1] " " a; print folder[a] > "/tmp/folders" }
    print folder[a] "/The " w[int(rand()*n)+1] " " w[int(rand()*n)+1] " of " w[int(rand()*n)+1] " " i ".pdf" > "/tmp/files"
  }
}'
tr '\\n' '\\0' < /tmp/folders | xargs -0 mkdir -p
perl -ne 'chomp; open(F, ">", $_) or die; print F "%%%%PDF-1.4 $_"; close F' /tmp/files
""" % (BOOKS, " ".join(WORDS))


def measure(server, label, paths):
    times = []
    for path in paths:
        started = time.perf_counter()
        server.call("GET", path)
        times.append((time.perf_counter() - started) * 1000)
    times.sort()
    p95 = times[int(len(times) * 0.95) - 1]
    print(f"| {label} | {statistics.median(times):.0f} ms | {p95:.0f} ms | {times[-1]:.0f} ms |")


with Server(sys.argv[1]) as server:
    server.books(FILL)
    server.start()
    server.sign_in("/setup")
    time.sleep(3)
    print(f"Memory, empty server: {server.memory_mb()[0]:.0f} MB")

    job = server.scan_books()
    assert job["progress"]["added"] == BOOKS, job
    seconds = (job["finished_at"] - job["started_at"]) / 1000
    print(f"First scan of {BOOKS:,} books: {seconds:.0f} s ({BOOKS / seconds:,.0f} books/s)")
    library = server.call("GET", "/libraries")[0]["id"]
    server.call("POST", f"/libraries/{library}/scan", {})
    job = server.wait_scan()
    assert job["progress"]["unchanged"] == BOOKS, job
    print(f"Scan with nothing changed: {(job['finished_at'] - job['started_at']) / 1000:.1f} s")
    print(f"Most memory while scanning: {server.memory_mb()[1]:.0f} MB")

    docker("restart", "--time", "20", server.name)
    server.wait_ready()
    server.sign_in()
    time.sleep(3)
    print(f"Memory after a restart: {server.memory_mb()[0]:.0f} MB")
    pages = range(1, max(2, BOOKS // 5000))
    print("\n| Request | Median | 95th percentile | Slowest |\n| --- | --- | --- | --- |")
    measure(server, "Library, by title", [f"/works?page={p}" for p in pages] * 3)
    measure(server, "Library, by author", [f"/works?sort=author&page={p}" for p in pages] * 3)
    measure(server, "Library, newest first", [f"/works?sort=added&order=desc&page={p}" for p in pages] * 3)
    measure(server, "Last page by title", [f"/works?page={BOOKS // 48}"] * 20)
    measure(server, "Search, one word", [f"/works?q={w}" for w in WORDS])
    measure(server, "Search, two words", [f"/works?q={a}%20{b}" for a, b in zip(WORDS, WORDS[1:])])
    measure(server, "Search, first letters", [f"/works?q={w[:2]}" for w in WORDS])
    measure(server, "All authors", ["/authors"] * 20)
    time.sleep(5)
    print(f"\nMemory after these requests: {server.memory_mb()[0]:.0f} MB")
