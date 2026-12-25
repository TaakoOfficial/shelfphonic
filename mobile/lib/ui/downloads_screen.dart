import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../downloads/downloads.dart';
import '../player/player_controller.dart';
import 'player_screen.dart';
import 'widgets.dart';

/// Books kept on the phone. Everything here works without a connection.
class DownloadsScreen extends StatelessWidget {
  const DownloadsScreen({super.key, required this.account});
  final Account account;

  Future<void> _play(BuildContext context, Download download) async {
    final player = account.player;
    if (player.current?.edition.id == download.editionId) {
      unawaited(player.play());
    } else {
      final cover = await account.covers.file(download.work.summary);
      unawaited(player.open(NowPlaying(download.work, download.edition, cover: cover)));
    }
    if (context.mounted) {
      await Navigator.push(context, MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: account)));
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.downloads,
    builder: (context, _) {
      final downloads = account.downloads;
      final all = downloads.all();
      if (all.isEmpty) {
        return Center(
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Text(
              account.me.canDownload
                  ? 'Books you download are listed here and play without a connection.'
                  : 'Your account may not download files.',
              textAlign: TextAlign.center,
            ),
          ),
        );
      }
      return ListView(
        children: [
          for (final download in all)
            ListTile(
              leading: SizedBox(
                width: 56,
                child: Cover(account: account, work: download.work.summary),
              ),
              title: Text(download.work.summary.title),
              subtitle: Text(
                download.complete
                    ? megabytes(download.size)
                    : downloads.errors[download.editionId] ??
                          '${megabytes(download.received)} of ${megabytes(download.size)}',
              ),
              onTap: download.complete ? () => _play(context, download) : null,
              trailing: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (downloads.isRunning(download.editionId))
                    IconButton(
                      tooltip: 'Pause download',
                      icon: const Icon(Icons.pause),
                      onPressed: () => downloads.cancel(download.editionId),
                    )
                  else if (!download.complete && account.me.canDownload)
                    IconButton(
                      tooltip: 'Resume download',
                      icon: const Icon(Icons.download),
                      onPressed: () => downloads.download(download.work, download.editionId),
                    ),
                  IconButton(
                    tooltip: 'Remove download',
                    icon: const Icon(Icons.delete_outline),
                    onPressed: () => downloads.remove(download.editionId),
                  ),
                ],
              ),
            ),
        ],
      );
    },
  );
}
