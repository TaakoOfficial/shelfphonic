import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';

/// The next book of a series while it is announced, and anything else worth saying about what
/// came, or did not come, next.
class UpNextBar extends StatelessWidget {
  const UpNextBar({super.key, required this.account});
  final Account account;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.continuation,
    builder: (context, _) {
      final continuation = account.continuation;
      final next = continuation.upNext;
      final note = continuation.note;
      if (next == null && note == null) return const SizedBox.shrink();
      return Material(
        color: Theme.of(context).colorScheme.secondaryContainer,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 8, 4),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (next != null) ...[
                Text(
                  'Next in ${next.series}, number ${next.sequence}: ${next.title}. '
                  'Starts in ${continuation.secondsLeft} s.',
                ),
                Wrap(
                  alignment: WrapAlignment.end,
                  children: [
                    TextButton(onPressed: continuation.stay, child: const Text("Don't play")),
                    TextButton(
                      onPressed: () => unawaited(continuation.playUpNext()),
                      child: const Text('Play now'),
                    ),
                  ],
                ),
              ],
              if (note != null)
                Row(
                  children: [
                    Expanded(child: Text(note)),
                    TextButton(onPressed: continuation.dismissNote, child: const Text('Dismiss')),
                  ],
                ),
            ],
          ),
        ),
      );
    },
  );
}
