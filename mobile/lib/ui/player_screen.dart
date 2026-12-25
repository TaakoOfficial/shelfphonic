import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../player/player_controller.dart';
import 'bookmarks.dart';
import 'lists.dart';
import 'up_next.dart';
import 'widgets.dart';

Cover _cover(Account account, NowPlaying playing) => Cover(
  account: account,
  work: playing.work?.summary,
  podcast: playing.episode == null
      ? null
      : (id: playing.episode!.episode.podcastId, version: playing.episode!.coverVersion),
);

/// What is playing, on one line. Nothing when nothing is.
class MiniPlayer extends StatelessWidget {
  const MiniPlayer({super.key, required this.account});
  final Account account;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.player,
    builder: (context, _) {
      final player = account.player;
      final book = player.current;
      if (book == null) return const SizedBox.shrink();
      return Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          UpNextBar(account: account),
          Material(
            elevation: 2,
            child: ListTile(
              leading: SizedBox(width: 40, child: _cover(account, book)),
              title: Text(book.title, maxLines: 1, overflow: TextOverflow.ellipsis),
              subtitle: Text(player.error ?? player.chapter?.title ?? clock(player.positionMs), maxLines: 1),
              trailing: IconButton(
                tooltip: player.playing ? 'Pause' : 'Play',
                icon: Icon(player.playing ? Icons.pause : Icons.play_arrow),
                onPressed: player.toggle,
              ),
              onTap: () => Navigator.push(
                context,
                MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: account)),
              ),
            ),
          ),
        ],
      );
    },
  );
}

class PlayerScreen extends StatefulWidget {
  const PlayerScreen({super.key, required this.account});
  final Account account;

  @override
  State<PlayerScreen> createState() => _PlayerScreenState();
}

class _PlayerScreenState extends State<PlayerScreen> {
  /// Where the slider is being dragged to.
  double? _dragged;

  String _sleepLabel(PlayerController player) {
    final sleep = player.sleep;
    if (sleep == null) return 'Sleep timer';
    final until = sleep.until;
    if (until == null) return 'Stops after this chapter';
    final left = until.difference(DateTime.now());
    return 'Stops in ${left.inMinutes + 1} min';
  }

  void _chapters(PlayerController player) {
    final chapters = player.current!.timeline.chapters;
    showModalBottomSheet<void>(
      context: context,
      builder: (context) => ListView(
        children: [
          for (final (i, chapter) in chapters.indexed)
            ListTile(
              selected: i == player.chapterIndex,
              title: Text(chapter.title),
              trailing: Text(clock(chapter.startMs)),
              onTap: () {
                player.seek(chapter.startMs);
                Navigator.pop(context);
              },
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: const Text('Now playing')),
    body: ListenableBuilder(
      listenable: widget.account.player,
      builder: (context, _) {
        final player = widget.account.player;
        final book = player.current;
        if (book == null) return const Center(child: Text('Nothing is playing.'));
        final text = Theme.of(context).textTheme;
        final duration = book.timeline.durationMs;
        final shown = _dragged ?? player.positionMs.toDouble();
        return ListView(
          padding: const EdgeInsets.all(24),
          children: [
            UpNextBar(account: widget.account),
            Center(child: SizedBox(width: 280, child: _cover(widget.account, book))),
            const SizedBox(height: 16),
            Text(book.title, textAlign: TextAlign.center, style: text.titleLarge),
            if (player.chapter != null) Text(player.chapter!.title, textAlign: TextAlign.center),
            if (player.error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  player.error!,
                  textAlign: TextAlign.center,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
            if (player.loading)
              const Padding(padding: EdgeInsets.only(top: 8), child: LinearProgressIndicator()),
            if (!book.timeline.known)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 8),
                child: Text(clock(shown.round()), textAlign: TextAlign.center),
              )
            else ...[
              Slider(
                value: shown.clamp(0, duration.toDouble()),
                max: duration.toDouble(),
                semanticFormatterCallback: (value) => clock(value.round()),
                onChanged: (value) => setState(() => _dragged = value),
                onChangeEnd: (value) {
                  setState(() => _dragged = null);
                  player.seek(value.round());
                },
              ),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [Text(clock(shown.round())), Text('-${clock(duration - shown.round())}')],
              ),
            ],
            Row(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                if (book.timeline.chapters.length > 1)
                  IconButton(
                    tooltip: 'Previous chapter',
                    onPressed: player.previousChapter,
                    icon: const Icon(Icons.skip_previous),
                  ),
                IconButton(
                  tooltip: 'Back 15 seconds',
                  iconSize: 36,
                  onPressed: () => player.skip(-skipBack),
                  icon: const Icon(Icons.fast_rewind),
                ),
                IconButton.filled(
                  key: const Key('toggle'),
                  tooltip: player.playing ? 'Pause' : 'Play',
                  iconSize: 48,
                  onPressed: player.toggle,
                  icon: Icon(player.playing ? Icons.pause : Icons.play_arrow),
                ),
                IconButton(
                  tooltip: 'Forward 30 seconds',
                  iconSize: 36,
                  onPressed: () => player.skip(skipForward),
                  icon: const Icon(Icons.fast_forward),
                ),
                if (book.timeline.chapters.length > 1)
                  IconButton(
                    tooltip: 'Next chapter',
                    onPressed: player.nextChapter,
                    icon: const Icon(Icons.skip_next),
                  ),
              ],
            ),
            const SizedBox(height: 16),
            Wrap(
              alignment: WrapAlignment.center,
              spacing: 8,
              children: [
                PopupMenuButton<double>(
                  tooltip: 'Speed',
                  initialValue: player.speed,
                  onSelected: player.setSpeed,
                  itemBuilder: (_) => [
                    for (final speed in speeds) PopupMenuItem(value: speed, child: Text('$speed×')),
                  ],
                  child: Chip(avatar: const Icon(Icons.speed), label: Text('${player.speed}×')),
                ),
                PopupMenuButton<int>(
                  tooltip: 'Sleep timer',
                  onSelected: (minutes) => switch (minutes) {
                    -1 => player.sleepAtEndOfChapter(),
                    0 => player.setSleep(null),
                    _ => player.setSleep(Duration(minutes: minutes)),
                  },
                  itemBuilder: (_) => [
                    const PopupMenuItem(value: 0, child: Text('Off')),
                    for (final minutes in const [5, 15, 30, 45, 60])
                      PopupMenuItem(value: minutes, child: Text('$minutes minutes')),
                    if (book.timeline.chapters.isNotEmpty)
                      const PopupMenuItem(value: -1, child: Text('End of chapter')),
                  ],
                  child: Chip(avatar: const Icon(Icons.bedtime), label: Text(_sleepLabel(player))),
                ),
                if (book.timeline.chapters.isNotEmpty)
                  ActionChip(
                    avatar: const Icon(Icons.list),
                    label: const Text('Chapters'),
                    onPressed: () => _chapters(player),
                  ),
                ActionChip(
                  avatar: const Icon(Icons.queue_music),
                  label: const Text('Queue'),
                  onPressed: () => Navigator.push(
                    context,
                    MaterialPageRoute<void>(builder: (_) => QueueScreen(account: widget.account)),
                  ),
                ),
                if (!book.isEpisode)
                  ActionChip(
                    avatar: const Icon(Icons.bookmark_outline),
                    label: const Text('Bookmarks'),
                    onPressed: () => BookmarksSheet.show(context, widget.account, book.id, player.positionMs),
                  ),
              ],
            ),
          ],
        );
      },
    ),
  );
}
