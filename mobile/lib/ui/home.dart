import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import 'account_screen.dart';
import 'downloads_screen.dart';
import 'library_screen.dart';
import 'lists.dart';
import 'player_screen.dart';
import 'podcasts.dart';

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.state, required this.account});
  final AppState state;
  final Account account;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  int _tab = 0;

  @override
  Widget build(BuildContext context) => Scaffold(
    body: SafeArea(
      bottom: false,
      child: Column(
        children: [
          if (widget.state.notice != null)
            MaterialBanner(
              content: Text(widget.state.notice!),
              actions: [
                TextButton(
                  onPressed: () => setState(() => widget.state.notice = null),
                  child: const Text('Dismiss'),
                ),
              ],
            ),
          if (widget.account.api.doubt != null)
            MaterialBanner(
              content: Text(widget.account.api.doubt!),
              actions: [
                TextButton(
                  key: const Key('sign-in-again'),
                  onPressed: () => unawaited(widget.state.signInAgain()),
                  child: const Text('Sign in again'),
                ),
              ],
            ),
          Expanded(
            child: IndexedStack(
              index: _tab,
              children: [
                LibraryScreen(account: widget.account),
                PodcastsScreen(account: widget.account, shown: _tab == 1),
                ListsScreen(account: widget.account, shown: _tab == 2),
                DownloadsScreen(account: widget.account),
                AccountScreen(state: widget.state, account: widget.account),
              ],
            ),
          ),
        ],
      ),
    ),
    bottomNavigationBar: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        MiniPlayer(account: widget.account),
        NavigationBar(
          selectedIndex: _tab,
          onDestinationSelected: (tab) => setState(() => _tab = tab),
          destinations: const [
            NavigationDestination(icon: Icon(Icons.library_books), label: 'Library'),
            NavigationDestination(icon: Icon(Icons.podcasts), label: 'Podcasts'),
            NavigationDestination(icon: Icon(Icons.playlist_play), label: 'Lists'),
            NavigationDestination(icon: Icon(Icons.download_done), label: 'Downloads'),
            NavigationDestination(icon: Icon(Icons.person), label: 'Account'),
          ],
        ),
      ],
    ),
  );
}
