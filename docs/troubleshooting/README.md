# Troubleshooting

Start with the log: `docker compose logs shelfphonic`. For more detail, set
`SHELFPHONIC_LOG=info,shelfphonic_server=debug`.

**"cannot listen on 127.0.0.1:8484", or Docker says the port is not available.**
Something else uses the port. On Windows, the system may also have reserved it, which
`netsh interface ipv4 show excludedportrange protocol=tcp` shows. Choose another: with Docker,
put `SHELFPHONIC_PORT=9090` in `.env`; without, set `SHELFPHONIC_LISTEN=127.0.0.1:9090`.

**"can't open the folder" when adding a library.**
Use the path as the server sees it. In the supplied Docker setup that is `/books`, not the
path on your computer. Then check that user 1000 may read the folder.

**A scan finds nothing.** Check the [supported formats](../../README.md#formats).

**A scan says a folder is empty.** The folder held books before and now has none, so
Shelfphonic assumes a drive is not connected. With Docker, a network drive connected after the
container started may stay invisible to it: run `docker compose restart`.

**New books don't show up by themselves.** The folder's system may not report changes (see
[Libraries](../user-guide.md#libraries)); scheduled scans and **Scan now** still work. If the log
says `cannot watch a library folder` on Linux, the limit on watched folders is probably too low:
raise `fs.inotify.max_user_watches` on the host.

**"FFprobe could not be started".** Install FFmpeg, or set `SHELFPHONIC_FFPROBE` to its path.
On Linux, an FFmpeg installed outside the system folders, or started by a wrapper script, may not
run inside its sandbox: set `SHELFPHONIC_TOOL_SANDBOX=false` to check, and prefer your system's
package.

**An import can't find the books.** Add the same folders as libraries and let the scan finish, then
choose the backup again. The report shows, for each folder of the other server, where its books
were found.

**A scheduled backup is missing.** Check that `SHELFPHONIC_BACKUP_INTERVAL_HOURS` is above
zero and setup is complete. Look in the server log for `scheduled backup failed`. Check free
space and that the server can write to the real `backups` directory inside the data folder.
The worker retries a failed copy in five minutes. It tries failed removals again after the
next successful copy. A file starting with `.shelfphonic-backup-` is an unfinished copy.
Use a verified `.db` file for [restore](../installation/README.md#backups).

**An import says the proxy refuses the file.** Backups include covers and can be large. Raise the
proxy's limit (`client_max_body_size` in nginx), or connect to the server directly.

**Everyone is told to wait before signing in again.** Behind a proxy, all visitors look like
one until you [name the proxy](../installation/README.md#tell-shelfphonic-about-the-proxy).

**The database is damaged.** Stop the server, run `shelfphonic check`, and
[restore a backup](../installation/README.md#backups). Copy the data folder first.
