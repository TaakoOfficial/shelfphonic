# Security

## Reporting a problem

Please don't open a public issue. Use **Report a vulnerability** on the repository's
Security tab. Say what an attacker needs, what they gain, and how to reproduce it.

Until 1.0, only the latest version gets fixes.

## What to expect of the server

The [threat model](docs/security/threat-model.md) lists the threats considered, the
controls in place, and the risks accepted. In short, if others can reach your server:

- Put it behind HTTPS. Shelfphonic does not do this itself.
- Set `SHELFPHONIC_SETUP_TOKEN` before the first start, so nobody else can claim it.
- Set `SHELFPHONIC_MEDIA_ROOTS`, so an administrator's account can't list other folders.
- Mount your books read-only.
