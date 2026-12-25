import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../downloads/downloads.dart';
import '../player/player_controller.dart';
import 'book_screen.dart';
import 'player_screen.dart';
import 'podcasts.dart';
import 'widgets.dart';

/// Books and episodes kept on the phone. Everything here works without a connection.
class DownloadsScreen extends StatelessWidget {
  const DownloadsScreen({super.key, required this.account});
  final Account account;

  Future<void> _play(BuildContext context, Download download) async {
    final player = account.player;
    if (download.episode case final episode?) {
      await playEpisode(context, account, episode);
      return;
    }
    final work = download.work!;
    if (download.edition.kind == 'ebook') {
      await readBook(context, account, work, download.edition);
      return;
    }
    if (player.current?.id == download.editionId) {
      unawaited(player.play());
    } else {
      final cover = await account.covers.file(work.summary);
      unawaited(player.open(NowPlaying(work, download.edition, cover: cover)));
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
                  ? 'Books and episodes you download are listed here and play without a connection.'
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
                child: Cover(
                  account: account,
                  work: download.work?.summary,
                  podcast: download.episode == null
                      ? null
                      : (id: download.episode!.episode.podcastId, version: download.episode!.coverVersion),
                ),
              ),
              title: Text(download.title),
              subtitle: Text(
                download.complete
                    ? megabytes(download.size ?? download.received)
                    : downloads.errors[download.editionId] ??
                          '${megabytes(download.received)}'
                              '${download.size == null ? '' : ' of ${megabytes(download.size!)}'}',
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
                      onPressed: () => downloads.resume(download),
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
