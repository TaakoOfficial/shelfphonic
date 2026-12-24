# 0032. API keys for scripts

## Context

A script could only use the API by holding an account's password and renewing 15-minute tokens
([ADR 0003](0003-sessions-and-tokens.md)). App passwords ([ADR 0011](0011-opds.md)) open one
read-only thing each, over Basic authentication.

## Decision

A signed-in person can make keys for themselves. A key is `shp_` and 256 random bits, shown once
and stored as a BLAKE3 hash, like a refresh token. It is sent as a bearer token. It has a name,
an optional expiry of up to ten years, can be limited to reading, and records when it was last
used, to within a minute.

**It acts as its owner, now.** Role, permissions and libraries are read on every request, so a key
never does more than the account can at that moment. An account that is turned off has no keys
that work, and deleting it deletes them.

**It can't decide who may sign in.** A key reaches only the parts of `/api/v1` on a list in the
code, chosen by the route the request matched. Accounts, passwords, two-step sign-in, passkeys,
app passwords, other keys, sessions, the sign-in provider, imports (which create accounts) and
webhooks are not on it. Of `/api/v1/auth` only `me` is. A part added later is closed to keys until
it is listed, and a test fails until somebody has said which it is. Keys don't work on the
Audiobookshelf routes, OPDS, KOReader sync, `/metrics`, in a cookie or in an address.

**Read only** means `GET` and `HEAD`. Some searches that send a body are therefore refused too.

**Making one** asks for the password, and a code on an account with two-step sign-in, so that a
borrowed session can't leave a way in that outlives it.

**Ending.** Keys are revoked one at a time by their owner, and all at once by everything that
shuts someone else out of the account: a new password (set by anyone), turning two-step sign-in
on, an administrator or the command line resetting a second factor, passkeys or a provider link,
and turning the account off. So does removing your own passkey or provider link, which may be
what signed in the session that made a key. Making and revoking are in the audit log.

**Administrators asked for a second step** ([ADR 0030](0030-admin-second-factor.md)). A key of
theirs administers only if the account has two-step sign-in, or the key was made in a session
opened with a passkey that is still there, as for sessions.

## Consequences

Whoever holds a key has the access it describes until it ends; there is no second factor on use.
Administrators can't list other people's keys, but can end them by any of the actions above. What
a key does is logged as its owner. There is no separate rate limit: keys are too long to guess.
An account removed at a sign-in provider but not here keeps its keys, so turn the account off.
