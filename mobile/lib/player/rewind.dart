/// How far to step back when listening resumes, by how long it had stopped, as the web
/// player does (docs/decisions/0035-continuous-listening.md).
library;

const _steps = [
  (Duration(days: 1), Duration(seconds: 30)),
  (Duration(hours: 1), Duration(seconds: 20)),
  (Duration(minutes: 10), Duration(seconds: 10)),
  (Duration(minutes: 1), Duration(seconds: 5)),
];

/// A pause under a minute, or a clock that went backwards, gives nothing.
Duration rewindFor(Duration paused) {
  for (final (atLeast, back) in _steps) {
    if (paused >= atLeast) return back;
  }
  return Duration.zero;
}
