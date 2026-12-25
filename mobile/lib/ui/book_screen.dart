import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../player/player_controller.dart';
import 'player_screen.dart';
import 'widgets.dart';

class BookScreen extends StatefulWidget {
  const BookScreen({super.key, required this.account, required this.work});
  final Account account;
  final WorkSummary work;

  @override
  State<BookScreen> createState() => _BookScreenState();
}

class _BookScreenState extends State<BookScreen> {
  WorkDetail? _detail;
  Edition? _edition;
  String? _error;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() => _error = null);
    try {
      final detail = WorkDetail.fromJson(
        await widget.account.api.get('/works/${widget.work.id}') as Map<String, dynamic>,
      );
      _show(detail);
    } on ApiException catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      // Without a connection, what was kept with a download is shown.
      final kept = widget.account.downloads.all().where((d) => d.work.id == widget.work.id);
      if (kept.isNotEmpty) {
        _show(kept.first.work);
      } else if (mounted) {
        setState(() => _error = error.message);
      }
    }
  }

  void _show(WorkDetail detail) {
    if (!mounted) return;
    setState(() {
      _detail = detail;
      final playable = detail.playable;
      _edition =
          playable.where((e) => e.id == detail.summary.progressEditionId).firstOrNull ?? playable.firstOrNull;
    });
  }

  Future<void> _play([int? at]) async {
    final detail = _detail!;
    final edition = _edition!;
    final player = widget.account.player;
    if (player.current?.edition.id == edition.id) {
      if (at != null) await player.seek(at);
      unawaited(player.play());
    } else {
      final cover = await widget.account.covers.file(detail.summary);
      unawaited(player.open(NowPlaying(detail, edition, cover: cover), at: at));
    }
    if (mounted) {
      await Navigator.push(
        context,
        MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: widget.account)),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final detail = _detail;
    return Scaffold(
      appBar: AppBar(title: Text(widget.work.title)),
      body: detail == null
          ? _error == null
                ? const Center(child: CircularProgressIndicator())
                : Retry(message: _error!, onRetry: _load)
          : _body(detail),
      bottomNavigationBar: SafeArea(child: MiniPlayer(account: widget.account)),
    );
  }

  Widget _body(WorkDetail detail) {
    final text = Theme.of(context).textTheme;
    final work = detail.summary;
    final edition = _edition;
    final playable = detail.playable;
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        Center(
          child: SizedBox(
            width: 220,
            child: Cover(account: widget.account, work: work),
          ),
        ),
        const SizedBox(height: 16),
        Text(work.title, style: text.headlineSmall),
        if (work.subtitle != null) Text(work.subtitle!, style: text.titleMedium),
        if (work.authors.isNotEmpty) Text('By ${work.authors.join(', ')}'),
        if (work.series.isNotEmpty) Text(work.series.join(', ')),
        if (edition != null) ...[
          if (edition.narrators.isNotEmpty) Text('Read by ${edition.narrators.join(', ')}'),
          Text(clock(edition.durationMs)),
        ],
        const SizedBox(height: 12),
        if (playable.length > 1)
          DropdownButton<String>(
            value: edition!.id,
            isExpanded: true,
            items: [
              for (final (i, e) in playable.indexed)
                DropdownMenuItem(
                  value: e.id,
                  child: Text(
                    'Recording ${i + 1}: ${e.narrators.isEmpty ? clock(e.durationMs) : e.narrators.join(', ')}',
                  ),
                ),
            ],
            onChanged: (id) => setState(() => _edition = playable.firstWhere((e) => e.id == id)),
          ),
        if (edition == null)
          Text(
            work.isAudiobook
                ? 'The audio of this book is missing from the server.'
                : 'This is an ebook. Reading is not part of the app yet.',
          )
        else ...[
          FilledButton.icon(
            key: const Key('play'),
            onPressed: _play,
            icon: const Icon(Icons.play_arrow),
            label: const Text('Play'),
          ),
          _DownloadControls(account: widget.account, work: detail, edition: edition),
        ],
        if (detail.description != null) ...[const SizedBox(height: 16), Text(detail.description!)],
        if (edition != null && edition.chapters.isNotEmpty) ...[
          const SizedBox(height: 16),
          Text('Chapters', style: text.titleMedium),
          for (final chapter in edition.chapters)
            ListTile(
              contentPadding: EdgeInsets.zero,
              title: Text(chapter.title),
              trailing: Text(clock(chapter.startMs)),
              onTap: () => _play(chapter.startMs),
            ),
        ],
      ],
    );
  }
}

class _DownloadControls extends StatelessWidget {
  const _DownloadControls({required this.account, required this.work, required this.edition});
  final Account account;
  final WorkDetail work;
  final Edition edition;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.downloads,
    builder: (context, _) {
      final downloads = account.downloads;
      final kept = downloads.find(edition.id);
      if (kept == null && !account.me.canDownload) return const SizedBox.shrink();
      final error = downloads.errors[edition.id];
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const SizedBox(height: 8),
          if (downloads.isRunning(edition.id)) ...[
            LinearProgressIndicator(value: kept == null || kept.size == 0 ? null : kept.received / kept.size),
            TextButton(onPressed: () => downloads.cancel(edition.id), child: const Text('Pause download')),
          ] else if (kept != null && kept.complete)
            OutlinedButton.icon(
              onPressed: () => downloads.remove(edition.id),
              icon: const Icon(Icons.delete_outline),
              label: const Text('Remove download'),
            )
          else ...[
            OutlinedButton.icon(
              key: const Key('download'),
              onPressed: () => downloads.download(work, edition.id),
              icon: const Icon(Icons.download),
              label: Text(
                kept == null
                    ? 'Download (${megabytes(edition.tracks.fold(0, (sum, f) => sum + f.size))})'
                    : 'Resume download',
              ),
            ),
            if (kept != null)
              TextButton(onPressed: () => downloads.remove(edition.id), child: const Text('Remove download')),
          ],
          if (error != null) Text(error, style: TextStyle(color: Theme.of(context).colorScheme.error)),
        ],
      );
    },
  );
}
