# 0030: Asking administrators for a second step

**Decision.** With `SHELFPHONIC_REQUIRE_ADMIN_TWO_FACTOR=true`, an administrator administers only
when their account has [two-step sign-in](0012-two-factor.md), or the session was opened with a
[passkey](0016-passkeys-and-openid-connect.md). It is off by default.

**Held back, not locked out.** Until then they are signed in and can read and download what the
account was granted, and add a second step on the account page. They can't manage people,
libraries or settings, edit books, manage podcasts or add books. The server says why
(`two_factor_needed`), and the web app shows it on every page. The check is made on each request,
so turning two-step sign-in off takes effect at once.

**Why the session counts.** A passkey added to an account does not stop its password from working
alone. So a password session of an account with only a passkey is held back, and the passkey has
to be used to sign in. Turning two-step sign-in on ends every other session, so the account
having it is enough.

**Apps.** Audiobookshelf apps sign in like a browser and follow the same rule. App passwords and
KOReader passwords only read; for them an account with two-step sign-in or any passkey counts.

**A server setting.** Set where the server runs, not in the web app, so that a stolen
administrator session can't switch it off. `shelfphonic reset-two-factor` still works for someone
who has lost their authenticator: they are held back until they set it up again.

**Not covered.** Signing in through a provider doesn't count, whatever the provider asked for.
Ordinary accounts with permission to edit are not asked.
