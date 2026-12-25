# 0042: Audiobook tools

## Decision

People with *Edit book details* can correct an audiobook's chapters and track order, get a report
of what looks wrong, and have new files made from it.

**Originals are only read.** There is no mode that writes into them, for anyone. Corrections live in
the database; anything written to disk is a new file in the output folder,
`SHELFPHONIC_OUTPUT_DIR`, or `output` in the data folder.

**Edits are locks.** Saving chapters or a track order locks `chapters` or `track_order` on the
edition. A scan then leaves chapters alone, or keeps the chosen order and adds new files at its
end. *Restore from the files* reads the files again and takes the lock away. Reordering moves
locked chapters with their tracks.

**Long work is a job.** Combining, writing details into copies, checking and restoring go through
one durable queue with one worker, at most 20 jobs waiting and one per book. A job can be
cancelled, shows how far it is, and starts again from nothing after a restart.

## New files

A job builds everything in `.shelfphonic-staging` inside the output folder, which scans skip, and
then renames one finished folder to `Author/Title [id]`. A name that is taken gets a number, so
nothing is replaced, and a job that fails, is cancelled or is interrupted leaves nothing behind.
The default folder is made at start. A configured one must already exist, so that a drive that
isn't connected is not filled in by its empty mount point.

A source whose size or time differs from the last scan is refused: a scan comes first.

**One M4B.** Each file is decoded to PCM, the server pipes it into one AAC encoder, and a last
step puts the audio, chapters, details and cover into the container without encoding again. The
chapters are placed by the measured length of each file, not by what its header claims. Loudness
normalisation is FFmpeg's `loudnorm` in one pass (I=-18, TP=-2, LRA=11).

**Details in copies.** Each file is copied without encoding again, with tags, its own chapters and
the cover where the format holds them. Bare AAC moves into an M4A.

## What the launcher gained

Writing is confined by Landlock. Where the kernel can't enforce it (Linux before 5.13, or where it
is blocked) the last step refuses to run, unless the operator turns the sandbox off with
`SHELFPHONIC_TOOL_SANDBOX=false`. macOS and Windows have no such confinement, as before.

A made copy does not carry the book's age rating. If the output folder is inside a library, a scan
adds the copy as unrated.

[ADR 0024](0024-media-tool-launcher.md) allowed FFmpeg to write no file at all. Three additions,
all through the same launcher and limits:

| Step | What it may reach |
|---|---|
| Decode | As before: one input, output to a pipe. Unchanged |
| Encode | No file at all: PCM in on standard input, AAC out on standard output, protocol `pipe` |
| Put together (mux) | Reads the named files only: the audio, the server's chapter list and its copy of the cover. Writes one file, which the server has just created empty |

For the last step, and only there:

- **The file-size limit is no longer zero.** It is set to what the new file should need: the input
  and 64 MiB of room, or twice the input when copying an original.
- **Landlock** lets the tool write and truncate that one file, not its folder, so it can make no
  other. The extra inputs are readable by name.
- **Two more demuxers**, `ffmetadata` and `jpeg_pipe`, each allowed only for the input the server
  itself wrote. The book's audio keeps the list of ADR 0024.

The consequence: when details are written into a copy, an original that takes over FFmpeg in this
step can fill that one new file with what it likes, up to the size limit. It still can't write
anything else, read anything it couldn't before (beyond the chapter list and cover), or reach the
network. When combining, the last step parses only audio the server's own encoder produced.

## Report

Missing, overlapping and out-of-range chapters, with half a second of slack, come from the
database. Duplicates are files with the same scan fingerprint, or the same hash of every byte,
among books the viewer can see. Damage and exact doubles need *Check the files*, which decodes
every file to the end and hashes it.

## What is not covered

- Saved places and bookmarks are times in the book. They are not moved when tracks are reordered.
- Made files are not removed by the server, and there is no limit on the space they use in all.
- Ogg, Opus and WAV copies get no cover.
- Storage must give a local path, which S3 and WebDAV do by way of the cache. Neither has been
  tried with these tools.
- If the output folder is inside a library, the next scan adds what was made as another edition
  or book.
- Windows and macOS have no sandbox, as before.

## Alternatives

Writing into the originals with an administrator's approval was left out: a new file does the same
job and can't lose anything. FFmpeg's `concat` demuxer would combine in one start, but takes a
list of file names that it then opens itself, and it needs tracks that share their settings.
