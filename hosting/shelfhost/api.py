"""A small HTTP API over the service, for a billing system on another machine. Run it on a
private address, or behind a web server that adds TLS."""

import hmac
import json
import logging
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlsplit

from . import HostingError

STATUS = {"invalid": 422, "not_found": 404, "exists": 409, "conflict": 409, "full": 409,
          "unreachable": 502, "refused": 502, "unhealthy": 502}
MAX_BODY = 64 * 1024

log = logging.getLogger("shelfhost")


def route(service, method, parts, body):
    """Instances are named by the caller's reference, or by their id."""
    if parts == ["ping"] and method == "GET":
        return {"ok": True, "nodes": len(service.inventory.nodes())}
    if parts[:1] != ["instances"]:
        raise HostingError("There is no such endpoint.", "not_found")
    if len(parts) == 1:
        if method == "GET":
            return [service.describe(i) for i in service.inventory.instances()]
        if method == "POST":
            if not body.get("ref"):
                raise HostingError("A reference is required.", "invalid")
            return service.create(ref=body["ref"], plan=body.get("plan"), domain=body.get("domain"),
                                  node=body.get("node"))
    elif len(parts) == 2:
        if method == "GET":
            instance = service.inventory.get(parts[1])
            shown = service.describe(instance, secrets_too=True)
            shown["status"] = service.status(instance["id"])[0] if instance["port"] is not None else None
            return shown
        if method == "DELETE":
            service.terminate(parts[1])
            return {"ok": True}
    elif len(parts) == 3:
        action = (method, parts[2])
        if action == ("POST", "suspend"):
            service.suspend(parts[1], body.get("message"))
            return {"ok": True}
        if action == ("POST", "reactivate"):
            service.reactivate(parts[1])
            return {"ok": True}
        if action == ("PUT", "plan"):
            shown = service.set_plan(parts[1], body.get("plan") or {}, replace=True)
            if "domain" in body:
                shown = service.set_domain(parts[1], body["domain"])
            return shown
    raise HostingError("There is no such endpoint.", "not_found")


def server(service, token, address, port):
    if len(token) < 32:
        raise HostingError("The API token must be at least 32 characters.", "invalid")

    class Handler(BaseHTTPRequestHandler):
        timeout = 60

        def answer(self, status, body):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)

        def handle_any(self):
            given = self.headers.get("Authorization", "")
            if not hmac.compare_digest(given.encode(), f"Bearer {token}".encode()):
                return self.answer(401, {"error": "The token is not right."})
            try:
                length = int(self.headers.get("Content-Length") or 0)
                if not 0 <= length <= MAX_BODY:
                    raise ValueError
                body = json.loads(self.rfile.read(length) or b"{}")
                if not isinstance(body, dict):
                    raise ValueError
            except ValueError:
                return self.answer(422, {"error": "The body must be a JSON object."})
            path = urlsplit(self.path).path.strip("/").split("/")
            if path[:1] != ["v1"]:
                return self.answer(404, {"error": "There is no such endpoint."})
            try:
                self.answer(200, route(service, self.command, [unquote(p) for p in path[1:]], body))
            except HostingError as error:
                self.answer(STATUS.get(error.code, 500), {"error": str(error)})
            except Exception:
                log.exception("a request failed")
                self.answer(500, {"error": "Something went wrong. The controller's log has the details."})

        do_GET = do_POST = do_PUT = do_DELETE = handle_any

        def log_message(self, text, *args):
            log.info("%s %s", self.address_string(), text % args)

    return ThreadingHTTPServer((address, port), Handler)
