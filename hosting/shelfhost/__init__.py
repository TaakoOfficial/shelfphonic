"""Provisions one isolated Shelfphonic server per customer on Docker hosts.

It talks to each server only through its management API, and the server knows nothing
about it. See hosting/README.md.
"""


class HostingError(Exception):
    """Something that can be said to whoever asked."""

    def __init__(self, message, code="failed"):
        super().__init__(message)
        self.code = code
