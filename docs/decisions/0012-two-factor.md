# 0012: Two-step sign-in

**Decision.** An account can ask for a time-based code (RFC 6238) as well as its password. The
codes are the kind every authenticator app makes: HMAC-SHA-1, six digits, thirty seconds, one
step of drift either way. It is each person's choice; there is no setting that forces it.

**Setting up.** The password is asked for again, so that someone who finds a signed-in browser
can't add their own authenticator and lock the owner out. Nothing changes until a code from the
new secret is confirmed, within ten minutes. Confirming signs out every other device, since
those signed in with a password alone.

**Signing in.** One request: `POST /auth/login` takes an optional `code`. With the right password
and no code the answer is `code_required`, and the client asks and sends both. There is no
half-signed-in state to store, expire or steal. It does tell someone who has the password that it
is right, as any second step must.

**Codes work once.** The time step of the last accepted code is kept, and only later ones count.
Checking and recording happen in one transaction on the single writer connection.

**Guessing.** A six-digit code has about a three in a million chance per try, with three steps
valid. The limits on passwords (200 failures per account every ten minutes) would allow far too
many, so codes have their own: after five wrong ones the account's authenticator codes are
refused for ten minutes, twice as long after each further five, up to a day. The count is in the
database, survives restarts and is cleared by a right code. Only someone who already has the
password can raise it.

**Recovery codes.** Ten, of 80 random bits each, shown once and stored as BLAKE3 hashes. They are
too long to guess, so they need no slow hash and keep working while authenticator codes are
locked. That is how the owner gets in while someone else is guessing.

**At rest.** Secrets are encrypted with `secrets.key`
([as bucket keys are](0005-bookwarehouse.md)), bound to their account. A database backup alone
reveals neither them nor the recovery codes. Restored without the key file, authenticator codes
are refused (never skipped): people use a recovery code, or are reset.

**Apps for Audiobookshelf.** Their sign-in has a username and a password and nothing else.
Letting it through with a password would undo the second step. Instead, such an account types the
six digits directly after the password, in the password box. Both are checked, the code is spent
like any other and counts towards the same lock. Recovery codes are not accepted there. A
password alone is refused with a sentence saying what to type. An app that stays signed in
renews its tokens without being asked again, like a browser; turning two-step sign-in on ends
those sessions. Refusing apps altogether was the other choice, and would have made people pick
between their phone app and the second step. `SHELFPHONIC_APP_API=false` still removes the
routes.

**Turning it off.** Takes the password and a code. An administrator can reset someone else's,
which also signs them out and removes their app passwords, but not their own. `shelfphonic reset-two-factor USERNAME` does the
same for anyone with access to the server, as the last resort. A new password, set by anyone,
leaves the second step in place. All of these are in the audit log.

Requiring it of administrators came later, in [ADR 0030](0030-admin-second-factor.md), and
passkeys and signing in with a provider in [ADR 0016](0016-passkeys-and-openid-connect.md).

## Added on review

- Turning it on removes app passwords made before, which need no second step either.
- A session is only started if the password, and the need for a code, are still as they were when
  checking began.
- A right password with a wrong code is audited under its own name, with the account.
