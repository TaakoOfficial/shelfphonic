# 0041. Outgoing email

## Context

People want books sent to e-readers that take them by email, want to hear that a request was
answered or a podcast has something new, and forget their passwords. All three need the server to
send mail, which it did not do.

## Decision

An administrator sets up one SMTP server. Without it nothing here is offered. The
[lettre](https://lettre.rs) library builds messages and speaks SMTP, with rustls. Its certificate
checking uses the system's trusted certificates.

**Connecting.** TLS from the start, or STARTTLS, which must be offered and succeed. Certificates
are always checked. Sending without TLS is a separate choice and only reaches networks listed in
`SHELFPHONIC_SMTP_ALLOW`. The server's name is resolved by us, and only addresses the outbound
rules allow are connected to, so a name can't be used to reach the private network. The password
is sealed with `secrets.key`, never returned, and has to be typed again when the server, port,
security or user name change.

**Headers.** Recipients and senders are one plain address each. Every other value that reaches a
header loses its control characters and line separators. The library writes the headers and picks
encodings. Attachment names are built from the title with a short list of allowed characters.

**Queues.** Sending never happens in the request that caused it. Letters (500 places, two at a
time) and books (20 places, one at a time) queue separately in the database. Failures that might
pass are tried again after 2 and 10 seconds.

**Across restarts.** A letter waits in `outgoing_letters`, with its address, subject and text
sealed together with `secrets.key` and bound to its row: they carry confirmation codes and reset
links, which are otherwise kept only as hashes. A book waits as its row in `ereader_sends`. Either
way the queue is part of the database, so backups and the move to or from PostgreSQL carry it.

- An attempt is counted before it is made, so something that brings the server down is tried three
  times in all, not for ever.
- A row is removed as soon as the mail server has taken the letter. A shutdown waits up to eight
  seconds for what is on its way. What is left of a window, a crash between acceptance and that
  write, sends a letter twice.
- A book is marked while the mail server may be taking it. One found so marked at start is shown
  as "may or may not have arrived" and not sent again, since its sender can ask for that. A letter
  has nobody to ask, so it is sent again.
- What waits expires: a reset link after its 30 minutes, an address code after its hour, everything
  else after a day. This also bounds what restoring an old backup sends a second time. It can't
  know what was sent after it was made.
- A backup restored without its `secrets.key` has letters nothing can read, which are dropped.

**E-readers.** A person keeps up to five addresses of their own. Sending needs the download
permission, and the edition must be one they may see, within their libraries and age limit. All of
this is read again when the book is actually sent. Only an ebook or comic in one file is sent, up
to a size the administrator sets (1 to 100 MB), ten an hour and thirty a day. Kindle addresses take
EPUB and PDF only. The history says "accepted by the mail server", because nothing more is ever
known. What the mail server said is logged and shown to an administrator's test, not to others.

**Addresses of accounts.** Each person gives their own, and it counts only once they type the code
sent to it, while signed in. A mistyped address therefore never receives anything about the account
but that code. Changing or removing it asks for the password, and a code where two-step sign-in is
on; the old address is told of a change. When an administrator or the command line sets someone's
password, the address is removed, since whoever had it may be why.

**Notifications** are off until chosen, go only to a confirmed address of a usable account, and are
limited to twenty a day for each. New episodes are only those a feed reading brought, not older than
two weeks, and not the first reading.

**Password recovery** needs outgoing mail and `SHELFPHONIC_PUBLIC_URL`; links are never built from
a request's `Host` header.

- Asking answers the same for any input, and the looking up happens after the answer, so neither
  content nor timing says whether an account exists. It is limited per client address, and each
  account gets at most three links an hour.
- A link holds 256 random bits after `#`, which browsers don't send to servers or proxies. Only a
  hash is stored. It works once, for 30 minutes, and dies when the password or address changes.
- Disabled and expired accounts get none, and can't use one made earlier. Accounts that only sign
  in through a provider have no password and get none.
- With two-step sign-in on, the authenticator code or a recovery code is also needed, with the same
  limits on guesses as signing in.
- Resetting signs the account out everywhere, removes app passwords and API keys, tells the address,
  and does not sign in. Without two-step sign-in it also removes passkeys and the provider link:
  whoever had the account could have added either with the password alone.
- Changing your own password removes the recovery address unless the request says to keep it. The
  web form shows the address and asks.

API keys reach none of this.

## Consequences

Whoever controls an account's mailbox can set its password, unless two-step sign-in is on. Whoever
administers the mail server, or can read what passes through it, can read reset links while they
last. Someone who knows a user name can have up to three mails an hour sent to its owner.

Mail can arrive twice, after a crash or a connection that drops just after the server took a
message. Delivery failures after acceptance (bounces, a service refusing a
sender) are not seen. No real mail service or device has been tried.
