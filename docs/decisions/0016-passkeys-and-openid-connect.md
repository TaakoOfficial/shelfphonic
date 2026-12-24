# 0016: Passkeys and signing in with a provider

**Decision.** Besides a password, an account can be signed in to with a passkey (WebAuthn), or
through one OpenID Connect provider that an administrator sets up. Passwords and
[two-step sign-in](0012-two-factor.md) stay as they are. Both new ways are optional.

**One fixed address.** Both need `SHELFPHONIC_PUBLIC_URL`. A passkey belongs to a host name, and a
provider sends people back to an address registered with it. Neither is taken from the `Host`
header, which anyone can write. Browsers offer passkeys only over https, or on `localhost`, and
never to a bare IP address. Changing the host name makes existing passkeys useless.

## Passkeys

The checks are [webauthn-rs](https://github.com/kanidm/webauthn-rs)'s. The authenticator must
verify its holder (PIN, fingerprint or face), so a passkey is two factors by itself and **no
two-step code is asked**. Signing in names no account: the authenticator offers the passkeys it
holds, so they are registered as discoverable, which the library does not ask for by itself. No
attestation is requested; which make of authenticator someone uses is their business.

**Adding one** asks for the password, and a code where the account has two-step sign-in, because
it is a lasting way in that skips both. Up to 20 to an account. Removing one needs only the
session, as revoking an app password does.

**Signing in** is counted by the limiter per client address only. There is no name to count
against, and a shared count would let one guesser lock out everyone. A challenge works once and
for ten minutes. A signature counter that goes backwards is refused.

## Signing in with a provider

The authorization code flow with PKCE, `state` and `nonce`. The protocol and the ID token checks
(signature, issuer, audience, expiry, nonce, access token hash) are the
[openidconnect](https://github.com/ramosbugs/openidconnect-rs) library's. Only public-key
signatures are accepted, and tokens naming another audience as well are refused. The trip is tied
to the browser with a cookie, so nobody can finish their own sign-in in someone else's.

**Who is who.** An account is found by the provider's issuer and subject, which the provider
promises never to change or give to another. **Never by username or email address**, verified or
not: a provider that lets people choose those would otherwise hand over accounts. A link is made
only by the account's signed-in owner, who types the password (and a code) first. An
administrator can remove a link but not make one.

**New accounts** are not made unless the administrator turns that on. When it is, anyone the
provider signs in gets an ordinary account with a name of its own, never an existing one, with no
password and, unless set otherwise, no libraries. Deleting such an account does not keep the
person out: they get a fresh one. Turn the account off instead.

**Two-step sign-in is still asked for** after the provider, on accounts that have it. Trusting the
provider's second step instead would have silently weakened an account whose owner asked for a
code. The session starts only after the code.

**Roles and permissions** are set in Shelfphonic alone. Claims such as groups are not read.

**Disabled accounts** can't be signed in to by any route. Turning an account off at the provider
does not end sessions already here, which last up to 30 days from their last use; turn it off
here too.

**Reaching the provider** goes through the [guarded outbound client](0005-bookwarehouse.md) with
its own list, `SHELFPHONIC_OIDC_ALLOW`, for providers on a private network. Redirects are not
followed. Plain http is sent only to listed addresses, since the client secret travels on it.
Answers are capped in size and time, and at most eight codes are exchanged at once.

**The client secret** is encrypted with `secrets.key`, bound to the issuer, so changing the issuer
address means typing it again, and it is never returned.

## Accounts without a password

Accounts the provider made have none. Where a change asks for the password, such an account must
instead have signed in within the last ten minutes. It can set a password that way, which it needs
for Audiobookshelf apps. The last way in to an account can't be removed by its owner.

## Losing things

An administrator can remove someone's passkeys or provider link, which signs them out.
`shelfphonic reset-sign-in-methods USERNAME` removes both from the command line. A new password
leaves them in place, as it does two-step sign-in, so after a break-in remove them as well.

## Libraries and licences

webauthn-rs is under MPL-2.0, which allows its files to be part of an AGPL-3.0 program.
openidconnect uses the `rsa` crate, which has a known timing weakness in private-key operations
(RUSTSEC-2023-0071). Shelfphonic only verifies with public keys, so `deny.toml` ignores it.

**Not done.** More than one provider, ending sessions when the provider signs someone out,
mapping provider groups to roles, and provider sign-in for phone apps. Asking administrators for
a second step came later, in [ADR 0030](0030-admin-second-factor.md).
