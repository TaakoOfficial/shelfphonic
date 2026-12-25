import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';

class AccountScreen extends StatelessWidget {
  const AccountScreen({super.key, required this.state, required this.account});
  final AppState state;
  final Account account;

  Future<void> _signOut(BuildContext context) async {
    await account.progress.flush();
    await account.listening.flush();
    await account.reading.flush();
    if (!context.mounted) return;
    final unsent = account.progress.pendingCount + account.reading.pendingCount;
    final unheard = account.listening.pendingCount;
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Sign out?'),
        content: Text(
          'Downloaded books and episodes are removed from this phone.'
          '${unsent == 0 ? '' : ' Your place in $unsent ${unsent == 1 ? 'title has' : 'titles has'} not reached '
                    'the server and will be lost.'}'
          '${unheard == 0 ? '' : ' Some listening time has not reached the server and will be lost.'}',
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
          TextButton(onPressed: () => Navigator.pop(context, true), child: const Text('Sign out')),
        ],
      ),
    );
    if (sure ?? false) await state.signOut();
  }

  @override
  Widget build(BuildContext context) => ListView(
    children: [
      ListTile(title: const Text('Signed in as'), subtitle: Text(account.me.username)),
      ListTile(title: const Text('Server'), subtitle: Text('${account.server}')),
      SwitchListTile(
        key: const Key('series'),
        title: const Text('Play the next book of a series'),
        subtitle: const Text('When a book ends and nothing is queued, after a 10 second countdown.'),
        value: state.seriesAutoplay,
        onChanged: state.setSeriesAutoplay,
      ),
      SwitchListTile(
        key: const Key('rewind'),
        title: const Text('Step back after a pause'),
        subtitle: const Text('5 to 30 seconds, depending on how long you were away.'),
        value: state.stepBack,
        onChanged: state.setStepBack,
      ),
      if (defaultTargetPlatform == TargetPlatform.android)
        SwitchListTile(
          key: const Key('car'),
          title: const Text('Android Auto'),
          subtitle: const Text(
            'Browse and play your books in the car. While this is on, other apps on this phone '
            'can also see their titles, authors and covers, and start them.',
          ),
          value: state.carAllowed,
          onChanged: state.setCarAllowed,
        ),
      Padding(
        padding: const EdgeInsets.all(16),
        child: OutlinedButton(
          key: const Key('sign-out'),
          onPressed: () => _signOut(context),
          child: const Text('Sign out'),
        ),
      ),
    ],
  );
}
