"""The central record of nodes and instances: one SQLite file on the control machine."""

import contextlib
import json
import os
import sqlite3
import threading
import time
from pathlib import Path

from . import HostingError

SCHEMA = """
CREATE TABLE IF NOT EXISTS nodes (
    name       TEXT PRIMARY KEY,
    context    TEXT NOT NULL,
    address    TEXT NOT NULL,
    bind       TEXT NOT NULL,
    port_first INTEGER NOT NULL,
    port_last  INTEGER NOT NULL,
    prefix     TEXT NOT NULL,
    tls        INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS instances (
    id               TEXT PRIMARY KEY,
    ref              TEXT UNIQUE,
    node             TEXT NOT NULL REFERENCES nodes (name),
    port             INTEGER,
    image            TEXT NOT NULL,
    domain           TEXT UNIQUE,
    state            TEXT NOT NULL,
    plan             TEXT NOT NULL,
    management_token TEXT NOT NULL,
    setup_token      TEXT NOT NULL,
    version          TEXT,
    healthy          INTEGER,
    usage            TEXT,
    seen_at          INTEGER,
    created_at       INTEGER NOT NULL,
    UNIQUE (node, port)
);
"""

_threads = threading.Lock()


class Inventory:
    def __init__(self, home):
        self.home = Path(home)
        self.home.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.path = self.home / "inventory.db"
        # It holds every instance's management token.
        os.close(os.open(self.path, os.O_CREAT | os.O_RDWR, 0o600))
        with self._open() as db:
            db.executescript(SCHEMA)

    @contextlib.contextmanager
    def _open(self):
        db = sqlite3.connect(self.path, timeout=30)
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA foreign_keys = ON")
        try:
            with db:
                yield db
        finally:
            db.close()

    @contextlib.contextmanager
    def lock(self):
        """Held while something is changed, so that two changes never run at once, whether
        they come from the command line or the API."""
        with _threads, open(self.home / "lock", "a+b") as handle:
            _lock_file(handle)
            try:
                yield
            finally:
                _unlock_file(handle)

    # Nodes

    def add_node(self, **node):
        with self._open() as db:
            try:
                db.execute(
                    "INSERT INTO nodes (name, context, address, bind, port_first, port_last, prefix, tls)"
                    " VALUES (:name, :context, :address, :bind, :port_first, :port_last, :prefix, :tls)",
                    node,
                )
            except sqlite3.IntegrityError:
                raise HostingError(f"There is already a node named {node['name']}.", "exists") from None

    def remove_node(self, name):
        with self._open() as db:
            if db.execute("SELECT 1 FROM instances WHERE node = ?", (name,)).fetchone():
                raise HostingError("That node still has instances.", "conflict")
            db.execute("DELETE FROM nodes WHERE name = ?", (name,))

    def node(self, name):
        with self._open() as db:
            row = db.execute("SELECT * FROM nodes WHERE name = ?", (name,)).fetchone()
        if row is None:
            raise HostingError(f"There is no node named {name}.", "not_found")
        return dict(row)

    def nodes(self):
        with self._open() as db:
            return [
                dict(row)
                for row in db.execute(
                    "SELECT n.*, (SELECT COUNT(*) FROM instances i WHERE i.node = n.name AND i.port IS NOT NULL)"
                    " AS instances FROM nodes n ORDER BY name"
                )
            ]

    def free_port(self, name):
        node = self.node(name)
        with self._open() as db:
            taken = {row[0] for row in db.execute("SELECT port FROM instances WHERE node = ?", (name,))}
        for port in range(node["port_first"], node["port_last"] + 1):
            if port not in taken:
                return port
        raise HostingError(f"Node {name} has no free port.", "full")

    # Instances

    def add(self, **instance):
        instance = {**instance, "plan": json.dumps(instance["plan"]), "created_at": int(time.time())}
        columns = ", ".join(instance)
        places = ", ".join(f":{name}" for name in instance)
        with self._open() as db:
            try:
                db.execute(f"INSERT INTO instances ({columns}) VALUES ({places})", instance)
            except sqlite3.IntegrityError:
                raise HostingError("That name, reference or domain is already in use.", "exists") from None

    def find(self, key):
        """By its id, or by the reference of whoever ordered it."""
        with self._open() as db:
            row = db.execute("SELECT * FROM instances WHERE id = ?1", (key,)).fetchone()
            row = row or db.execute("SELECT * FROM instances WHERE ref = ?1", (key,)).fetchone()
        return None if row is None else self._instance(row)

    def get(self, key):
        found = self.find(key)
        if found is None:
            raise HostingError(f"There is no instance {key}.", "not_found")
        return found

    def instances(self):
        with self._open() as db:
            return [self._instance(row) for row in db.execute("SELECT * FROM instances ORDER BY id")]

    def update(self, instance_id, **changes):
        for name in ("plan", "usage"):
            if changes.get(name) is not None:
                changes[name] = json.dumps(changes[name])
        sets = ", ".join(f"{name} = :{name}" for name in changes)
        with self._open() as db:
            try:
                db.execute(f"UPDATE instances SET {sets} WHERE id = :key", {**changes, "key": instance_id})
            except sqlite3.IntegrityError:
                raise HostingError("That domain or port is already in use.", "exists") from None

    def forget(self, instance_id):
        with self._open() as db:
            db.execute("DELETE FROM instances WHERE id = ?", (instance_id,))

    @staticmethod
    def _instance(row):
        found = dict(row)
        found["plan"] = json.loads(found["plan"])
        found["usage"] = json.loads(found["usage"]) if found["usage"] else None
        return found


if os.name == "nt":
    import msvcrt

    def _lock_file(handle):
        handle.seek(0)
        while True:
            try:
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                return
            except OSError:
                time.sleep(0.2)

    def _unlock_file(handle):
        handle.seek(0)
        msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)

else:
    import fcntl

    def _lock_file(handle):
        fcntl.flock(handle, fcntl.LOCK_EX)

    def _unlock_file(handle):
        fcntl.flock(handle, fcntl.LOCK_UN)
