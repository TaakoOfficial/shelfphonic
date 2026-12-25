"""What can be done with instances. The command line and the API both come through here."""

import os
import re
import secrets
import shutil
import tempfile
import time
from pathlib import Path

from . import HostingError
from .docker import HELPER_IMAGE, Docker, pipe
from .inventory import Inventory
from .management import Management

ROOT = Path(__file__).resolve().parent.parent
NAME = re.compile(r"[a-z0-9][a-z0-9-]{0,30}")
HOSTNAME = re.compile(r"(?=.{1,253}$)[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)+")

GIB = 1024**3
# Plan entry -> the server's limit and what one unit of it is.
LIMITS = {
    "users": ("max_users", 1),
    "libraries": ("max_libraries", 1),
    "storage_gb": ("max_storage_bytes", GIB),
    "transfer_gb": ("monthly_transfer_bytes", GIB),
    "rate_mbit": ("max_bytes_per_second", 125_000),
    "conversions": ("max_conversions", 1),
}
# Held by Docker rather than by the server.
RESOURCES = ("memory_mb", "cpus")


def check_plan(plan):
    """A plan with only known entries, each a number that is not negative."""
    unknown = set(plan) - set(LIMITS) - set(RESOURCES)
    if unknown:
        raise HostingError(f"A plan has no entry {sorted(unknown)[0]}.", "invalid")
    checked = {}
    for name, value in plan.items():
        if value is None or value == "":
            continue
        try:
            number = float(value)
        except (TypeError, ValueError):
            raise HostingError(f"{name} must be a number.", "invalid") from None
        if not 0 <= number < 1e9 or (name in RESOURCES and number == 0):
            raise HostingError(f"{name} is out of range.", "invalid")
        checked[name] = int(number) if number.is_integer() else number
    return checked


def limits_of(plan):
    return {limit: int(plan[name] * unit) for name, (limit, unit) in LIMITS.items() if name in plan}


def check_domain(domain):
    if not domain:
        return None
    domain = domain.strip().rstrip(".").lower()
    if not HOSTNAME.fullmatch(domain):
        raise HostingError(f"{domain!r} is not a domain name.", "invalid")
    return domain


class Service:
    def __init__(self, home=None, image=None):
        self.inventory = Inventory(home or os.environ.get("SHELFHOST_HOME") or Path.home() / ".shelfhost")
        self.image = image or os.environ.get("SHELFHOST_IMAGE") or "shelfphonic:latest"

    # Nodes

    def add_node(self, name, context="", address="127.0.0.1", bind="127.0.0.1", ports=(20000, 20999),
                 prefix="sp-", tls=True):
        if not NAME.fullmatch(name) or not NAME.fullmatch(prefix):
            raise HostingError("Use small letters, digits and dashes.", "invalid")
        first, last = ports
        if not 1 <= first <= last <= 65535:
            raise HostingError("The port range is not valid.", "invalid")
        Docker(context).run("version", "--format", "{{.Server.Version}}")
        with self.inventory.lock():
            self.inventory.add_node(name=name, context=context, address=address, bind=bind,
                                    port_first=first, port_last=last, prefix=prefix, tls=int(tls))

    # Where things are

    def _node(self, instance):
        node = self.inventory.node(instance["node"])
        return node, Docker(node["context"])

    @staticmethod
    def _project(node, instance):
        return f"{node['prefix']}{instance['id']}"

    def management(self, instance):
        node = self.inventory.node(instance["node"])
        if instance["port"] is None:
            raise HostingError("That instance has been terminated.", "conflict")
        return Management(node["address"], instance["port"], instance["management_token"])

    def _environment(self, node, docker, instance):
        project = self._project(node, instance)
        if not docker.succeeds("network", "inspect", project):
            docker.run("network", "create", project)
        plan = instance["plan"]
        public, proxies = "", ""
        if instance["domain"]:
            # Only a server with a domain sits behind the proxy, which is in its network.
            proxies = docker.run(
                "network", "inspect", project, "--format", "{{range .IPAM.Config}}{{.Subnet}},{{end}}"
            ).stdout.strip().strip(",")
            public = f"{'https' if node['tls'] else 'http'}://{instance['domain']}"
        return {
            "SP_PROJECT": project,
            "SP_IMAGE": instance["image"],
            "SP_BIND": node["bind"],
            "SP_PORT": str(instance["port"]),
            "SP_MANAGEMENT_TOKEN": instance["management_token"],
            "SP_SETUP_TOKEN": instance["setup_token"],
            "SP_PUBLIC_URL": public,
            "SP_TRUSTED_PROXIES": proxies,
            "SP_MEMORY": f"{plan.get('memory_mb', 1024)}m",
            "SP_CPUS": str(plan.get("cpus", 1)),
        }

    def _compose(self, instance, *args):
        node, docker = self._node(instance)
        env = self._environment(node, docker, instance)
        return docker.run("compose", "-p", env["SP_PROJECT"], "-f", str(ROOT / "compose.yml"), *args, env=env)

    def _up(self, instance):
        self._compose(instance, "up", "-d", "--remove-orphans")
        self.management(instance).wait_ready()

    def url(self, instance):
        node = self.inventory.node(instance["node"])
        if instance["domain"] and self._has_proxy(node):
            return f"{'https' if node['tls'] else 'http'}://{instance['domain']}"
        return f"http://{node['address']}:{instance['port']}"

    def describe(self, instance, secrets_too=False):
        shown = {k: v for k, v in instance.items() if k not in ("management_token", "setup_token")}
        if instance["port"] is not None:
            shown["url"] = self.url(instance)
        if secrets_too:
            shown["setup_token"] = instance["setup_token"]
        return shown

    # Provisioning

    def _choose_node(self):
        nodes = [n for n in self.inventory.nodes() if n["instances"] <= n["port_last"] - n["port_first"]]
        if not nodes:
            raise HostingError("No node has room. Add one.", "full")
        return min(nodes, key=lambda n: (n["instances"], n["name"]))["name"]

    def create(self, instance_id=None, ref=None, node=None, plan=None, domain=None, image=None):
        """Makes a server and applies its plan. Asking again with the same reference finishes
        or returns the one already there, so that a caller may safely repeat itself."""
        plan = check_plan(plan or {})
        domain = check_domain(domain)
        ref = str(ref) if ref not in (None, "") else None
        instance_id = instance_id or "c" + secrets.token_hex(5)
        if not NAME.fullmatch(instance_id):
            raise HostingError("An instance name is small letters, digits and dashes.", "invalid")
        with self.inventory.lock():
            instance = self.inventory.find(ref) if ref else None
            if instance is None:
                if self.inventory.find(instance_id):
                    raise HostingError(f"There is already an instance {instance_id}.", "exists")
                node = node or self._choose_node()
                self.inventory.add(
                    id=instance_id, ref=ref, node=node, port=self.inventory.free_port(node),
                    image=image or self.image, domain=domain, state="provisioning", plan=plan,
                    management_token=secrets.token_hex(32), setup_token=secrets.token_urlsafe(18),
                )
                instance = self.inventory.get(instance_id)
            if instance["state"] in ("provisioning", "failed"):
                try:
                    self._up(instance)
                    self.management(instance).call("PUT", "/limits", limits_of(instance["plan"]))
                    self._route(instance)
                except HostingError:
                    self.inventory.update(instance["id"], state="failed")
                    raise
                self.inventory.update(instance["id"], state="active")
                self._observe(instance)
            return self.describe(self.inventory.get(instance["id"]), secrets_too=True)

    def set_plan(self, key, changes, replace=False):
        """Entries given are changed, and one given as empty is taken away."""
        checked = check_plan(changes)
        with self.inventory.lock():
            instance = self.inventory.get(key)
            old = instance["plan"]
            plan = {} if replace else dict(old)
            plan.update(checked)
            for name, value in changes.items():
                if value in (None, ""):
                    plan.pop(name, None)
            instance["plan"] = plan
            if any(old.get(r) != plan.get(r) for r in RESOURCES):
                self._up(instance)
            self.management(instance).call("PUT", "/limits", limits_of(plan))
            self.inventory.update(instance["id"], plan=plan)
            return self.describe(self.inventory.get(instance["id"]))

    def suspend(self, key, message=None):
        with self.inventory.lock():
            instance = self.inventory.get(key)
            self.management(instance).call("POST", "/suspend", {"message": message})
            self.inventory.update(instance["id"], state="suspended")

    def reactivate(self, key):
        with self.inventory.lock():
            instance = self.inventory.get(key)
            self.management(instance).call("POST", "/reactivate")
            self.inventory.update(instance["id"], state="active")

    def brand(self, key, name=None, accent=None, support_url=None, logo=None, remove_logo=False):
        with self.inventory.lock():
            management = self.management(self.inventory.get(key))
            current = management.call("GET", "/branding")
            branding = {k: current[k] for k in ("name", "accent_color", "support_url")}
            for entry, value in (("name", name), ("accent_color", accent), ("support_url", support_url)):
                if value is not None:
                    branding[entry] = value or None
            management.call("PUT", "/branding", branding)
            if logo:
                data = Path(logo).read_bytes()
                management.call("PUT", "/branding/logo", data, kind="application/octet-stream")
            elif remove_logo:
                management.call("DELETE", "/branding/logo")
            return management.call("GET", "/branding")

    def upgrade(self, key, image, backup_to):
        """Puts an instance on another image, after fetching a backup: a newer server changes
        the database when it starts, so the old image may not be able to go back."""
        with self.inventory.lock():
            instance = self.inventory.get(key)
            taken = self.backup(instance["id"], backup_to)
            previous = instance["image"]
            instance["image"] = image
            node, docker = self._node(instance)
            if not docker.succeeds("image", "inspect", image):
                docker.run("pull", image)
            try:
                self._up(instance)
            except HostingError as error:
                raise HostingError(
                    f"The new image did not start: {error} It was on {previous}, and a backup is "
                    f"at {taken}.", "unhealthy") from None
            self.inventory.update(instance["id"], image=image)
            self._observe(instance)
            return self.describe(self.inventory.get(instance["id"]))

    def backup(self, key, folder):
        """Takes a snapshot of the database now and fetches it."""
        management = self.management(self.inventory.get(key))
        taken = management.call("POST", "/backups", timeout=600)
        folder = Path(folder)
        folder.mkdir(parents=True, exist_ok=True)
        target = folder / f"{self.inventory.get(key)['id']}-{taken['name']}"
        partial = target.with_suffix(".part")
        with management.request("GET", f"/backups/{taken['name']}", timeout=600) as response:
            handle = os.open(partial, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
            with os.fdopen(handle, "wb") as out:
                shutil.copyfileobj(response, out)
        if partial.stat().st_size != taken["size"]:
            partial.unlink()
            raise HostingError("The backup arrived incomplete.", "failed")
        partial.replace(target)
        return target

    # Inventory

    def _observe(self, instance):
        try:
            status = self.management(instance).call("GET", "/status", timeout=30)
        except HostingError as error:
            self.inventory.update(instance["id"], healthy=0)
            return {"id": instance["id"], "healthy": False, "error": str(error)}
        self.inventory.update(
            instance["id"], healthy=int(status["healthy"]), version=status["version"],
            usage=status["usage"], seen_at=int(time.time()),
        )
        return {"id": instance["id"], **status}

    def status(self, key=None):
        """Asks each server how it is, and records the answers."""
        instances = [self.inventory.get(key)] if key else self.inventory.instances()
        return [self._observe(i) for i in instances if i["port"] is not None]

    # Domains

    def _proxy(self, node):
        return f"{node['prefix']}proxy", f"{node['prefix']}proxy-proxy-1"

    def _has_proxy(self, node):
        _, container = self._proxy(node)
        return Docker(node["context"]).succeeds("container", "inspect", container)

    def proxy_up(self, node_name, bind="0.0.0.0", http_port=80, https_port=443):
        node = self.inventory.node(node_name)
        docker = Docker(node["context"])
        project, container = self._proxy(node)
        env = {"PROXY_BIND": bind, "PROXY_HTTP_PORT": str(http_port), "PROXY_HTTPS_PORT": str(https_port)}
        compose = ("compose", "-p", project, "-f", str(ROOT / "proxy" / "compose.yml"))
        with self.inventory.lock():
            docker.run(*compose, "up", "-d", env=env)
            docker.run("exec", container, "mkdir", "-p", "/etc/caddy/sites")
            docker.run("cp", str(ROOT / "proxy" / "Caddyfile"), f"{container}:/etc/caddy/Caddyfile")
            self._reload(docker, container)
            for instance in self.inventory.instances():
                if instance["node"] == node_name and instance["port"] is not None:
                    self._route(instance)

    @staticmethod
    def _reload(docker, container):
        for _ in range(20):
            done = docker.run("exec", container, "caddy", "reload", "--config", "/etc/caddy/Caddyfile",
                              check=False)
            if done.returncode == 0:
                return
            time.sleep(0.5)
        raise HostingError("The proxy did not accept its configuration.", "failed")

    def _route(self, instance):
        """Points the instance's domain at it, or removes what did."""
        node, docker = self._node(instance)
        _, container = self._proxy(node)
        if not self._has_proxy(node):
            return
        project = self._project(node, instance)
        site = f"/etc/caddy/sites/{project}.caddy"
        if not instance["domain"]:
            docker.run("exec", container, "rm", "-f", site)
        else:
            joined = docker.run("network", "connect", project, container, check=False)
            if joined.returncode != 0 and "already exists" not in joined.stderr:
                raise HostingError("The proxy could not join the instance's network.", "docker")
            scheme = "" if node["tls"] else "http://"
            # Management and metrics are never offered to the outside.
            text = (
                f"{scheme}{instance['domain']} {{\n"
                "\t@private path /management /management/* /metrics\n"
                "\trespond @private 404\n"
                f"\treverse_proxy {project}:8484\n"
                "}\n"
            )
            with tempfile.TemporaryDirectory() as scratch:
                local = Path(scratch) / "site.caddy"
                local.write_text(text, encoding="utf-8", newline="\n")
                docker.run("cp", str(local), f"{container}:{site}")
        self._reload(docker, container)

    def set_domain(self, key, domain):
        domain = check_domain(domain)
        with self.inventory.lock():
            instance = self.inventory.get(key)
            previous = instance["domain"]
            if domain == previous:
                return self.describe(instance)
            self.inventory.update(instance["id"], domain=domain)
            instance["domain"] = domain
            try:
                self._up(instance)
                self._route(instance)
            except HostingError:
                self.inventory.update(instance["id"], domain=previous)
                raise
            return self.describe(instance)

    # Removing and moving

    def _unroute(self, instance):
        node, docker = self._node(instance)
        _, container = self._proxy(node)
        if self._has_proxy(node):
            docker.run("exec", container, "rm", "-f", f"/etc/caddy/sites/{self._project(node, instance)}.caddy")
            self._reload(docker, container)
            docker.run("network", "disconnect", self._project(node, instance), container, check=False)

    def _remove(self, instance, data):
        """Takes the containers and network of an instance off its node."""
        node, docker = self._node(instance)
        project = self._project(node, instance)
        self._unroute(instance)
        self._compose(instance, "down", *(["--volumes"] if data else []))
        docker.run("network", "rm", project, check=False)

    def terminate(self, key, keep_data=False, backup_to=None):
        with self.inventory.lock():
            instance = self.inventory.get(key)
            if instance["port"] is not None:
                if backup_to:
                    self.backup(instance["id"], backup_to)
                self._remove(instance, data=not keep_data)
            elif not keep_data:
                node, docker = self._node(instance)
                for volume in ("data", "media"):
                    docker.run("volume", "rm", "-f", f"{self._project(node, instance)}_{volume}")
            if keep_data:
                self.inventory.update(instance["id"], state="terminated", port=None, ref=None, domain=None)
            else:
                self.inventory.forget(instance["id"])

    def migrate(self, key, to, remove_source=False):
        """Moves an instance, with its database, keys and files, to another node. The
        original is stopped first and left until the copy answers and holds the same."""
        with self.inventory.lock():
            source = self.inventory.get(key)
            if source["node"] == to or source["port"] is None:
                raise HostingError("The instance is not somewhere it can be moved from.", "invalid")
            source_node, source_docker = self._node(source)
            target_node = self.inventory.node(to)
            target_docker = Docker(target_node["context"])
            target = {**source, "node": to, "port": self.inventory.free_port(to)}
            from_project = self._project(source_node, source)
            to_project = self._project(target_node, target)
            for volume in ("data", "media"):
                if target_docker.succeeds("volume", "inspect", f"{to_project}_{volume}"):
                    raise HostingError(
                        f"Node {to} already holds data for this instance ({to_project}_{volume}). "
                        "Remove it first if it is stale.", "conflict")
            before = self.management(source).call("GET", "/status")
            self._send_image(source["image"], source_docker, target_docker)
            self._compose(source, "stop")
            try:
                self._compose(target, "create")
                for volume in ("data", "media"):
                    pipe(
                        source_docker,
                        ("run", "--rm", "-v", f"{from_project}_{volume}:/from:ro", HELPER_IMAGE,
                         "tar", "-C", "/from", "-cf", "-", "."),
                        target_docker,
                        ("run", "--rm", "-i", "-v", f"{to_project}_{volume}:/to", HELPER_IMAGE,
                         "tar", "-C", "/to", "-xpf", "-"),
                    )
                self._up(target)
                after = self.management(target).call("GET", "/status")
                for count in ("users", "libraries", "books"):
                    if after["usage"][count] != before["usage"][count]:
                        raise HostingError(f"The copy holds a different number of {count}.", "failed")
            except BaseException:
                self._compose(target, "down", "--volumes")
                target_docker.run("network", "rm", to_project, check=False)
                self._compose(source, "start")
                raise
            self._unroute(source)
            self.inventory.update(source["id"], node=to, port=target["port"])
            moved = self.inventory.get(source["id"])
            self._route(moved)
            self._observe(moved)
            if remove_source:
                self._compose(source, "down", "--volumes")
                source_docker.run("network", "rm", from_project, check=False)
            else:
                # Its containers go, so that nothing starts it again; its data stays.
                self._compose(source, "down")
                source_docker.run("network", "rm", from_project, check=False)
            return self.describe(moved)

    def purge(self, key, node_name):
        """Removes what a move left behind on a node the instance is no longer on."""
        with self.inventory.lock():
            instance = self.inventory.get(key)
            if instance["node"] == node_name:
                raise HostingError("The instance is on that node.", "invalid")
            node = self.inventory.node(node_name)
            for volume in ("data", "media"):
                Docker(node["context"]).run("volume", "rm", "-f", f"{self._project(node, instance)}_{volume}")

    @staticmethod
    def _send_image(image, source, target):
        if target.succeeds("image", "inspect", image):
            return
        if not target.succeeds("pull", image):
            pipe(source, ("save", image), target, ("load",))
