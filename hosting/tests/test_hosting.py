"""The hosting tool and the WHMCS module against real servers in Docker.

    cd hosting && python -m unittest discover -s tests -v

Needs a Docker daemon, and builds the server image from this repository unless
SHELFHOST_TEST_IMAGE names one that exists. Two "nodes" are made on the one daemon, told
apart by their prefix. Everything it makes starts with "sptest-" and is removed again.
The controller listens on port 9091 and the instances and proxy on 19091 to 19098;
SHELFHOST_TEST_PORT moves the latter if something else is using them.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

HOSTING = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HOSTING))

from shelfhost import HostingError  # noqa: E402
from shelfhost.api import server  # noqa: E402
from shelfhost.service import Service  # noqa: E402

IMAGE = os.environ.get("SHELFHOST_TEST_IMAGE") or "shelfphonic:hosting-test"
PHP_IMAGE = "php:8.3-cli"
PASSWORD = "correct horse battery"
API_PORT = 9091
FIRST = int(os.environ.get("SHELFHOST_TEST_PORT") or 19091)
A_PORTS, B_PORTS = (FIRST, FIRST + 2), (FIRST + 3, FIRST + 5)
PROXY_HTTP, PROXY_HTTPS = FIRST + 6, FIRST + 7
API_TOKEN = "test-controller-token-0123456789abcdef"


def docker(*args, check=True):
    done = subprocess.run(["docker", *args], capture_output=True, text=True, encoding="utf-8",
                          errors="replace")
    if check and done.returncode != 0:
        raise AssertionError(f"docker {' '.join(args[:3])}: {done.stderr}")
    return done


def clean_up():
    for kind, listing, remove in (
        ("container", ("ps", "-a", "--format", "{{.Names}}"), ("rm", "-f", "-v")),
        ("volume", ("volume", "ls", "--format", "{{.Name}}"), ("volume", "rm", "-f")),
        ("network", ("network", "ls", "--format", "{{.Name}}"), ("network", "rm")),
    ):
        names = [n for n in docker(*listing).stdout.split() if n.startswith("sptest-")]
        if names:
            docker(*remove, *names, check=False)


def fetch(url, body=None, token=None, host=None, method=None):
    """The status and the decoded answer."""
    headers = {}
    if body is not None:
        body = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if host:
        headers["Host"] = host
    request = urllib.request.Request(url, data=body, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=300) as response:
            data = response.read()
            status = response.status
    except urllib.error.HTTPError as error:
        data, status = error.read(), error.code
    try:
        return status, json.loads(data)
    except ValueError:
        return status, data


def write_book(path):
    with zipfile.ZipFile(path, "w") as book:
        book.writestr("mimetype", "application/epub+zip")
        book.writestr(
            "META-INF/container.xml",
            '<?xml version="1.0"?><container version="1.0" '
            'xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
            '<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/>'
            "</rootfiles></container>",
        )
        book.writestr(
            "book.opf",
            '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" '
            'unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
            '<dc:identifier id="id">urn:test:moved</dc:identifier><dc:title>The Moved Book</dc:title>'
            "<dc:language>en</dc:language></metadata>"
            '<manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest>'
            '<spine><itemref idref="c"/></spine></package>',
        )
        book.writestr("c.xhtml", '<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Text.</p></body></html>')


class Hosting(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if docker("image", "inspect", IMAGE, check=False).returncode != 0:
            subprocess.run(["docker", "build", "-t", IMAGE, str(HOSTING.parent)], check=True)
        clean_up()
        cls.scratch = Path(tempfile.mkdtemp(prefix="shelfhost-test-"))
        cls.service = Service(cls.scratch / "home", IMAGE)
        cls.service.add_node("a", prefix="sptest-a-", ports=A_PORTS, tls=False)
        cls.service.add_node("b", prefix="sptest-b-", ports=B_PORTS, tls=False)

    @classmethod
    def tearDownClass(cls):
        clean_up()
        shutil.rmtree(cls.scratch, ignore_errors=True)

    def tearDown(self):
        for instance in self.service.inventory.instances():
            self.service.terminate(instance["id"])

    def cli(self, *args):
        done = subprocess.run(
            [sys.executable, "-m", "shelfhost", "--home", str(self.scratch / "home"), "--image", IMAGE,
             *args],
            cwd=HOSTING, capture_output=True, text=True, encoding="utf-8",
        )
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout) if done.stdout else None

    def management(self, instance_id, method="GET", path="/status"):
        return self.service.management(self.service.inventory.get(instance_id)).call(method, path)

    def set_up(self, url):
        """Makes the first administrator, as the customer would, and returns their token."""
        setup_token = self.service.inventory.instances()[0]["setup_token"]
        status, session = fetch(f"{url}/api/v1/setup", {
            "username": "admin", "password": PASSWORD, "setup_token": setup_token})
        self.assertEqual(status, 200, session)
        return session["access_token"]

    def test_provisioning_gives_each_customer_their_own_server(self):
        one = self.cli("create", "one", "--ref", "order-1", "--node", "a", "--users", "1",
                       "--storage-gb", "1", "--memory-mb", "512")
        two = self.cli("create", "two", "--node", "a")
        again = self.cli("create", "--ref", "order-1", "--node", "a")
        self.assertEqual(again["id"], "one")
        self.assertEqual(len(self.cli("list")), 2)

        limits = self.management("one", path="/limits")
        self.assertEqual(limits["max_users"], 1)
        self.assertEqual(limits["max_storage_bytes"], 1024**3)
        self.assertIsNone(self.management("two", path="/limits")["max_users"])
        memory = docker("inspect", "sptest-a-one-shelfphonic-1", "--format", "{{.HostConfig.Memory}}")
        self.assertEqual(int(memory.stdout), 512 * 1024 * 1024)

        # Separate databases and separate secrets.
        status, answer = fetch(f"{one['url']}/api/v1/setup", {
            "username": "admin", "password": PASSWORD, "setup_token": two["setup_token"]})
        self.assertEqual(answer["error"]["code"], "wrong_setup_token", status)
        self.set_up(one["url"])
        self.assertFalse(fetch(f"{one['url']}/api/v1/setup")[1]["needs_setup"])
        self.assertTrue(fetch(f"{two['url']}/api/v1/setup")[1]["needs_setup"])
        other = self.service.inventory.get("two")["management_token"]
        self.assertEqual(fetch(f"{one['url']}/management/v1/status", token=other)[0], 401)

        seen = {entry["id"]: entry for entry in self.cli("status")}
        self.assertTrue(seen["one"]["healthy"])
        self.assertEqual(seen["one"]["usage"]["users"], 1)
        self.assertTrue(seen["one"]["version"])
        listed = {entry["id"]: entry for entry in self.cli("list")}
        self.assertEqual(listed["one"]["version"], seen["one"]["version"])
        self.assertNotIn("management_token", listed["one"])
        self.assertNotIn("setup_token", listed["one"])

    def test_suspending_branding_limits_and_backups(self):
        made = self.cli("create", "shop", "--node", "a")
        token = self.set_up(made["url"])
        libraries = f"{made['url']}/api/v1/libraries"

        self.cli("suspend", "shop", "--message", "Payment is overdue.")
        status, answer = fetch(libraries, token=token)
        self.assertEqual((status, answer["error"]["code"]), (403, "instance_suspended"))
        self.assertEqual(fetch(f"{made['url']}/health/ready")[0], 200)
        self.cli("reactivate", "shop")
        self.assertEqual(fetch(libraries, token=token)[0], 200)

        branding = self.cli("brand", "shop", "--name", "Corner Books", "--accent", "#2f6f4f")
        self.assertEqual(branding["name"], "Corner Books")
        public = fetch(f"{made['url']}/api/v1/instance")[1]
        self.assertEqual((public["name"], public["accent_color"]), ("Corner Books", "#2f6f4f"))

        self.cli("plan", "shop", "--libraries", "0")
        status, answer = fetch(libraries, {"name": "Books", "paths": ["/media"]}, token=token)
        self.assertEqual((status, answer["error"]["code"]), (409, "library_limit"))
        self.cli("plan", "shop", "--libraries", "")
        self.assertIsNone(self.management("shop", path="/limits")["max_libraries"])

        taken = self.cli("backup", "shop", "--out", str(self.scratch / "backups"))
        self.assertEqual(Path(taken["file"]).read_bytes()[:16], b"SQLite format 3\0")

        docker("tag", IMAGE, "sptest-upgrade:next")
        self.addCleanup(docker, "rmi", "sptest-upgrade:next", check=False)
        upgraded = self.cli("upgrade", "shop", "sptest-upgrade:next",
                            "--backup-to", str(self.scratch / "before"))
        self.assertEqual(upgraded["image"], "sptest-upgrade:next")
        running = docker("inspect", "sptest-a-shop-shelfphonic-1", "--format", "{{.Config.Image}}")
        self.assertEqual(running.stdout.strip(), "sptest-upgrade:next")
        self.assertEqual(len(list((self.scratch / "before").glob("shop-*.db"))), 1)
        self.assertEqual(fetch(libraries, token=token)[0], 200)

        self.cli("terminate", "shop", "--backup-to", str(self.scratch / "last"))
        self.assertEqual(len(list((self.scratch / "last").glob("shop-*.db"))), 1)
        self.assertEqual(self.cli("list"), [])
        self.assertNotIn("sptest-a-shop_data", docker("volume", "ls", "--format", "{{.Name}}").stdout)

    def test_a_domain_is_served_by_the_proxy_without_the_management_api(self):
        self.service.proxy_up("a", bind="127.0.0.1", http_port=PROXY_HTTP, https_port=PROXY_HTTPS)
        self.addCleanup(docker, "rm", "-f", "sptest-a-proxy-proxy-1", check=False)
        made = self.cli("create", "web", "--node", "a", "--domain", "Books.Example.test")
        self.assertEqual(made["url"], "http://books.example.test")
        proxy = f"http://127.0.0.1:{PROXY_HTTP}"

        status, public = fetch(f"{proxy}/api/v1/instance", host="books.example.test")
        self.assertEqual((status, public["suspended"]), (200, False))
        token = self.service.inventory.get("web")["management_token"]
        for path in ("/management/v1/status", "/metrics"):
            self.assertEqual(fetch(proxy + path, token=token, host="books.example.test")[0], 404)

        with self.assertRaises(HostingError):
            self.service.create("other", node="a", domain="books.example.test")

        self.cli("domain", "web", "shelf.example.test")
        self.assertEqual(fetch(f"{proxy}/health/ready", host="shelf.example.test")[0], 200)
        status, body = fetch(f"{proxy}/api/v1/instance", host="books.example.test")
        self.assertFalse(isinstance(body, dict), "the old domain still reaches the server")

    def test_migration_moves_data_and_a_failed_one_leaves_the_original(self):
        made = self.cli("create", "move", "--node", "a", "--users", "5")
        token = self.set_up(made["url"])
        write_book(self.scratch / "book.epub")
        container = "sptest-a-move-shelfphonic-1"
        docker("run", "--rm", "-v", "sptest-a-move_media:/media", "alpine:3", "mkdir", "/media/books")
        docker("cp", str(self.scratch / "book.epub"), f"{container}:/media/books/book.epub")
        status, answer = fetch(f"{made['url']}/api/v1/libraries",
                               {"name": "Books", "paths": ["/media/books"]}, token=token)
        self.assertEqual(status, 200, answer)
        self.wait_for(lambda: self.management("move")["usage"]["books"] == 1)

        # Something else holds the port the move would use, so the copy can't start.
        docker("run", "-d", "--name", "sptest-blocker", "-p", f"127.0.0.1:{B_PORTS[0]}:80", "alpine:3",
               "sleep", "300")
        with self.assertRaises(HostingError):
            self.service.migrate("move", "b")
        docker("rm", "-f", "sptest-blocker")
        self.assertEqual(self.service.inventory.get("move")["node"], "a")
        self.assertEqual(self.management("move")["usage"]["books"], 1)
        volumes = docker("volume", "ls", "--format", "{{.Name}}").stdout.split()
        self.assertNotIn("sptest-b-move_data", volumes)

        moved = self.cli("migrate", "move", "b")
        self.assertEqual(moved["node"], "b")
        self.assertIn(f":{B_PORTS[0]}", moved["url"])
        status, session = fetch(f"{moved['url']}/api/v1/auth/login",
                                {"username": "admin", "password": PASSWORD})
        self.assertEqual(status, 200, session)
        usage = self.management("move")["usage"]
        self.assertEqual((usage["users"], usage["libraries"], usage["books"]), (1, 1, 1))
        self.assertEqual(self.management("move", path="/limits")["max_users"], 5)
        running = docker("ps", "-a", "--format", "{{.Names}}").stdout.split()
        self.assertNotIn(container, running)

        # The old data stays until it is asked for.
        self.assertIn("sptest-a-move_data", docker("volume", "ls", "--format", "{{.Name}}").stdout)
        with self.assertRaises(HostingError):
            self.service.migrate("move", "a")
        self.cli("purge", "move", "a")
        self.assertNotIn("sptest-a-move_data", docker("volume", "ls", "--format", "{{.Name}}").stdout)

    def wait_for(self, done):
        for _ in range(100):
            if done():
                return
            threading.Event().wait(0.2)
        self.fail("it did not happen")

    def test_the_whmcs_module_through_the_controller(self):
        running = server(self.service, API_TOKEN, "127.0.0.1", API_PORT)
        thread = threading.Thread(target=running.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(running.server_close)
        self.addCleanup(running.shutdown)

        api = f"http://127.0.0.1:{API_PORT}/v1"
        self.assertEqual(fetch(f"{api}/instances")[0], 401)
        self.assertEqual(fetch(f"{api}/instances", token="x" * 40)[0], 401)
        self.assertEqual(fetch(f"{api}/instances", {"plan": {}}, token=API_TOKEN)[0], 422)
        self.assertEqual(fetch(f"{api}/instances", {"ref": "r", "plan": {"rows": 1}}, token=API_TOKEN)[0], 422)

        linux = sys.platform.startswith("linux")
        controller = "127.0.0.1" if linux else "host.docker.internal"
        php = ["run", "--rm", *(["--network", "host"] if linux else []),
               "-v", f"{HOSTING / 'whmcs'}:/whmcs:ro", "-v", f"{HOSTING / 'tests'}:/tests:ro", PHP_IMAGE, "php"]

        for source in ("/whmcs/modules/servers/shelfphonic/shelfphonic.php", "/tests/whmcs_call.php"):
            self.assertIn("No syntax errors", docker(*php, "-l", source).stdout)

        params = {
            "serviceid": 42, "serverhostname": controller, "serverport": API_PORT,
            "serveraccesshash": API_TOKEN, "serversecure": False, "domain": "",
            "configoption1": "3", "configoption2": "2", "configoption3": "10",
            "configoption4": "", "configoption5": "", "configoption6": "1",
            "configoption7": "768", "configoption8": "a",
        }

        def call(function, **changes):
            done = docker(*php, "/tests/whmcs_call.php", function, json.dumps({**params, **changes}))
            answer = json.loads(done.stdout)
            self.assertNotIn(API_TOKEN, answer["log"], "the token was logged")
            return answer["result"]

        self.assertEqual(call("TestConnection"), {"success": True, "error": ""})
        self.assertFalse(call("TestConnection", serveraccesshash="wrong")["success"])

        self.assertEqual(call("CreateAccount"), "success")
        self.assertEqual(call("CreateAccount"), "success")
        [instance] = self.service.inventory.instances()
        self.assertEqual((instance["ref"], instance["node"]), ("whmcs-42", "a"))
        limits = self.management(instance["id"], path="/limits")
        self.assertEqual(
            (limits["max_users"], limits["max_libraries"], limits["max_storage_bytes"],
             limits["monthly_transfer_bytes"], limits["max_conversions"]),
            (3, 2, 10 * 1024**3, None, 1))

        area = call("ClientArea")
        self.assertEqual(area["vars"]["setupToken"], instance["setup_token"])
        url = area["vars"]["url"]
        self.set_up(url)
        self.assertEqual(call("ClientArea")["vars"]["setupToken"], "")

        self.assertEqual(call("SuspendAccount", suspendreason="Overdue"), "success")
        status = self.management(instance["id"])
        # The reason is a note for staff, so it is not passed on.
        self.assertIsNone(status["suspension"]["message"])
        self.assertEqual(call("UnsuspendAccount"), "success")
        self.assertIsNone(self.management(instance["id"])["suspension"])

        self.assertEqual(call("ChangePackage", configoption1="10", configoption2="", configoption7="1024"),
                         "success")
        limits = self.management(instance["id"], path="/limits")
        self.assertEqual((limits["max_users"], limits["max_libraries"]), (10, None))
        self.assertIn("must be a number", call("ChangePackage", configoption1="ten"))

        self.assertEqual(call("TerminateAccount"), "success")
        self.assertEqual(self.service.inventory.instances(), [])
        self.assertEqual(call("TerminateAccount"), "success")
        self.assertIn("no instance", call("SuspendAccount"))
        self.assertIn("can't be reached", call("CreateAccount", serverport=9))


if __name__ == "__main__":
    unittest.main()
