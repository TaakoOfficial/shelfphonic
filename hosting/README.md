# Hosting Shelfphonic for others

Tools for running one Shelfphonic server per customer on Docker hosts. The server itself does
not need any of this. See [ADR 0043](../docs/decisions/0043-hosting-management.md) for why it
is built this way.

## What you need

- A control machine with Python 3.11 or newer and the `docker` command with Compose. Nothing
  else to install.
- One or more Docker hosts, the control machine included if you like. Other hosts are reached
  with [Docker contexts](https://docs.docker.com/engine/manage-resources/contexts/), and their
  instances' ports must be reachable from the control machine over a **private** network.
- The server image on each node, from a registry or built with `docker build -t shelfphonic .`
  at the top of this repository. A move sends the image along if the new node can't pull it.

Run the commands from this folder.

```sh
python -m shelfhost node-add first                       # this machine
docker context create second --docker host=ssh://ops@10.0.0.12
python -m shelfhost node-add second --context second --address 10.0.0.12 --bind 10.0.0.12
python -m shelfhost create acme --users 5 --storage-gb 200 --transfer-gb 500 --memory-mb 1024
python -m shelfhost show acme                            # its address and setup code
```

`--address` is where this machine reaches the node's instances, and `--bind` the address they
are published on there. Both are `127.0.0.1` unless said otherwise. The link to an instance
is plain HTTP, so never bind to a public address.

| Command | What it does |
| --- | --- |
| `create [ID] [--ref R] [--node N] [--domain D]` | A new instance. Repeating it with the same `--ref` is safe. |
| `plan ID --users 10 --rate-mbit 20` | Change limits. An empty value takes one away. |
| `suspend ID [--message M]`, `reactivate ID` | Stop and resume serving. Nothing is deleted. |
| `brand ID --name N --accent '#2f6f4f' --support-url U --logo F` | What its users see. |
| `domain ID books.example.com` | Serve it there. Without a domain, removes it. |
| `backup ID --out DIR` | Take a database snapshot now and fetch it. |
| `upgrade ID IMAGE --backup-to DIR` | Put an instance on another image. |
| `status [ID]` | Ask each instance for its health, version and use, and record them. |
| `list`, `show ID`, `node-list` | The inventory. |
| `migrate ID NODE [--remove-source]` | Move an instance, with its data, to another node. |
| `purge ID NODE` | Delete what a move left on the old node. |
| `terminate ID [--backup-to DIR] [--keep-data]` | Remove an instance. Without `--keep-data` its data is deleted. |

Plan entries: `--users`, `--libraries`, `--storage-gb`, `--transfer-gb` (a month),
`--rate-mbit`, `--conversions`, `--memory-mb` (1024) and `--cpus` (1). Changing the last two
restarts the instance.

## The inventory

`~/.shelfhost`, or `--home` or `SHELFHOST_HOME`, holds `inventory.db`: nodes, instances, their
plans, versions and last seen health. **It holds every instance's management token.** Keep it
private and back it up; without it the tool can't manage what it made.

## Customers' files

Each instance has a `data` volume (database, keys, backups) and a `media` volume, seen by the
server as `/media`. Customers add books by uploading them, from free sources, or by connecting
their own S3 bucket or WebDAV server. To load files for them, copy into the media volume, for
example `docker cp books/. sp-acme-shelfphonic-1:/media/`, and make them readable by all.

## Domains

```sh
python -m shelfhost proxy-up first          # once per node; ports 80 and 443
python -m shelfhost domain acme books.example.com
```

Point the domain at the node first. [Caddy](https://caddyserver.com/) gets the certificate.
It refuses `/management` and `/metrics` from outside. `node-add --no-tls` serves plain HTTP,
for a node behind something else that does TLS. A move to another node needs a proxy there
and the domain pointed at it.

## Backups

Every instance takes a daily snapshot of its database into its data volume and keeps seven.
That is not a copy elsewhere: fetch them with `backup` on a schedule (cron, Task Scheduler),
and back up the volumes, which hold the keys and the books, with your node's own tools. To
restore a snapshot, follow [the installation guide](../docs/installation/README.md#manual-backups-and-restore)
inside the instance's data volume, then run `plan ID` with the plan again, as limits and
suspension come back as they were when the snapshot was taken.

## Upgrades

```sh
python -m shelfhost upgrade acme shelfphonic:0.2.0 --backup-to backups
```

This fetches a database snapshot, pulls the image if the node doesn't have it, and restarts
the instance on it. The database is upgraded as the server starts, so going back may need the
snapshot. `--image` or `SHELFHOST_IMAGE` set what new instances get.

## The controller API

For a billing system on another machine:

```sh
SHELFHOST_API_TOKEN=<32 characters or more> python -m shelfhost serve --address 10.0.0.2 --port 8750
```

It speaks plain HTTP: keep it on a private network, or put a web server with TLS in front.
The token gives control of every instance. Requests carry `Authorization: Bearer <token>`.

| Request | What it does |
| --- | --- |
| `GET /v1/ping` | Checks the token. |
| `GET /v1/instances` | The inventory. |
| `POST /v1/instances` `{"ref", "plan", "domain"?, "node"?}` | Create; repeating the `ref` is safe. |
| `GET /v1/instances/{ref}` | Address, setup code and status. |
| `POST /v1/instances/{ref}/suspend` `{"message"?}`, `…/reactivate` | |
| `PUT /v1/instances/{ref}/plan` `{"plan", "domain"?}` | Replaces the whole plan. |
| `DELETE /v1/instances/{ref}` | Removes the instance **and its data**. |

## WHMCS

Copy `whmcs/modules/servers/shelfphonic` into the `modules/servers` folder of WHMCS. Add a
server with the controller's hostname and port, its token as the access hash or password, and
"Secure" if it is behind TLS. Make a product that uses the module and set the plan in its
module settings. Terminating a service deletes its data, so decide when WHMCS may do that.

The module has been checked with PHP's linter and by calling its functions against a running
controller and instances, with WHMCS's logging function stood in. **It has not been run inside
a WHMCS installation.** Try it in a test installation first. It does not report usage back to
WHMCS.

## Tests

```sh
python -m unittest discover -s tests -v
```

Needs Docker. Builds the image if `shelfphonic:hosting-test` isn't there, so remove that tag
after changing the server. The controller listens on port 9091 and the instances on 19091 to
19098 (`SHELFHOST_TEST_PORT` moves those).
