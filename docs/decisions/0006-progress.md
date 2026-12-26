# 0006: The newest action decides the listening position

**Decision.** Progress belongs to one person and one edition, and holds a position, whether the
book is finished, and when the person was there. A report replaces what is stored only if it is
newer. How far along a position is never matters.

Clients say how long ago a position was heard (`age_ms`), not at what time. The server subtracts
that from its own clock.

**Why.** "Furthest wins" makes going back impossible and lets one accidental jump to the end stick.
Device clocks can be wrong by hours, but a device can measure how much time has passed. Tying
progress to the edition keeps two narrators' recordings apart, and lets progress follow a book whose
files are moved. When an edition's tracks are reordered the stored position moves with the audio
and keeps its time, so it never wins over a newer report
([ADR 0042](0042-audiobook-tools.md#places-follow-the-audio)).

**Consequences.** Two devices playing the same book at once take turns overwriting each other. The
web player asks for the latest position when resumed after a minute's pause. If a device's clock is
changed while it has unsent reports, their age is wrong.

The [backlog](../development/backlog.md) had planned an append-only log of reports. It is left out
until something needs the history: listening statistics will.
