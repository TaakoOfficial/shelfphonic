"""The client of one server's management API."""

import http.client
import json
import time
import urllib.error
import urllib.request

from . import HostingError


class Management:
    def __init__(self, address, port, token):
        self.base = f"http://{address}:{port}"
        self.token = token

    def request(self, method, path, body=None, kind="application/json", timeout=60):
        """Returns the open response."""
        if body is not None and kind == "application/json":
            body = json.dumps(body).encode()
        headers = {"Authorization": f"Bearer {self.token}"}
        if body is not None:
            headers["Content-Type"] = kind
        request = urllib.request.Request(
            f"{self.base}/management/v1{path}", data=body, method=method, headers=headers
        )
        try:
            return urllib.request.urlopen(request, timeout=timeout)
        except urllib.error.HTTPError as error:
            raise HostingError(f"The server refused: {_reason(error)}", "refused") from None
        except (OSError, http.client.HTTPException) as error:
            raise HostingError(f"The server can't be reached: {error}", "unreachable") from None

    def call(self, method, path, body=None, **options):
        try:
            with self.request(method, path, body, **options) as response:
                data = response.read()
            return json.loads(data) if data else None
        except (OSError, ValueError, http.client.HTTPException):
            raise HostingError("What answered is not the instance.", "unreachable") from None

    def wait_ready(self, seconds=120):
        """Until this very instance answers: something else listening on the port, which
        does not know the token, is not it."""
        until = time.monotonic() + seconds
        while True:
            try:
                if "version" in self.call("GET", "/status", timeout=10):
                    return
                problem = "What answered is not the instance."
            except (HostingError, TypeError) as error:
                problem = str(error)
            if time.monotonic() > until:
                raise HostingError(f"The server did not become ready in time. {problem}", "unhealthy")
            time.sleep(0.5)


def _reason(error):
    try:
        return json.loads(error.read())["error"]["message"]
    except (ValueError, KeyError, TypeError):
        return f"status {error.code}"
