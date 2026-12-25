import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../player/play_queue.dart';
import '../player/player_controller.dart';
import 'lists.dart';
import 'player_screen.dart';
import 'reader_screen.dart';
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
      final kept = widget.account.downloads.all().where((d) => d.work?.id == widget.work.id);
      if (kept.isNotEmpty) {
        _show(kept.first.work!);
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
    if (player.current?.id == edition.id) {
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
        for (final (i, ebook) in detail.readable.indexed) ...[
          FilledButton.tonalIcon(
            key: Key(i == 0 ? 'read' : 'read-$i'),
            onPressed: () => readBook(context, widget.account, detail, ebook),
            icon: const Icon(Icons.auto_stories),
            label: Text(
              detail.readable.length == 1
                  ? 'Read'
                  : 'Read ${ebook.files.first.format.toUpperCase()} (${i + 1})',
            ),
          ),
          DownloadControls(
            account: widget.account,
            id: ebook.id,
            size: null,
            what: 'ebook',
            onDownload: () => widget.account.downloads.download(detail, ebook.id),
          ),
          const SizedBox(height: 8),
        ],
        if (edition == null) ...[
          if (work.isAudiobook)
            const Text('The audio of this book is missing from the server.')
          else if (detail.readable.isEmpty)
            const Text('This book is missing from the server.'),
        ] else ...[
          FilledButton.icon(
            key: const Key('play'),
            onPressed: _play,
            icon: const Icon(Icons.play_arrow),
            label: const Text('Play'),
          ),
          DownloadControls(
            account: widget.account,
            id: edition.id,
            formats: edition.tracks.map((f) => f.format),
            size: edition.tracks.fold<int>(0, (sum, f) => sum + f.size),
            onDownload: () => widget.account.downloads.download(detail, edition.id),
          ),
          TextButton.icon(
            key: const Key('queue-add'),
            onPressed: () => say(
              context,
              widget.account.queue.add(
                    QueueItem(
                      episode: false,
                      id: edition.id,
                      page: detail.id,
                      title: work.title,
                      by: work.authors.join(', '),
                    ),
                  )
                  ? 'Added to the queue.'
                  : 'The queue is full.',
            ),
            icon: const Icon(Icons.queue_music),
            label: const Text('Add to queue'),
          ),
        ],
        if (detail.editions.any((e) => e.present))
          TextButton.icon(
            key: const Key('list-add'),
            onPressed: () => addToList(
              context,
              widget.account,
              work,
              (edition ?? detail.editions.firstWhere((e) => e.present)).id,
            ),
            icon: const Icon(Icons.playlist_add),
            label: const Text('Add to a list'),
          ),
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

/// Opens an ebook.
Future<void> readBook(BuildContext context, Account account, WorkDetail work, Edition edition) =>
    Navigator.push(
      context,
      MaterialPageRoute<void>(
        builder: (_) => ReaderScreen(account: account, work: work, edition: edition),
      ),
    );
