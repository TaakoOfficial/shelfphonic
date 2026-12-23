# 0003. Short JWT access tokens backed by server-side sessions

**Decision.** Logging in creates a `sessions` row. The access token is an HS256 JWT
naming that session, valid for 15 minutes. The refresh token is 256 random bits, stored
as a hash and replaced on every use. Every request also checks that the session is live.

**Why JWT if there is a lookup anyway?** Audiobookshelf clients expect a JWT and may
read its expiry. The lookup is an indexed read on an embedded database, and it makes
revocation, disabling an account and permission changes take effect at once.

**Reuse.** Presenting an already-replaced refresh token revokes the session. For 30
seconds after a rotation the previous token is still accepted, because a phone that
lost the response would otherwise be logged out. If the new token has never been used, the
previous one stays valid beyond that: the reply was evidently lost, and the phone may not be back
online for hours. Once the new token has been used, a replay revokes the session as before.

**Signing key.** Stored in the data directory, not the database, so a database backup
does not contain it. Losing it only forces clients to refresh.
