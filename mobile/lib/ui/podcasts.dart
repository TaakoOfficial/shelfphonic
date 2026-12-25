import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../player/play_queue.dart';
import '../player/player_controller.dart';
import '../progress/progress_sync.dart';
import 'lists.dart';
import 'player_screen.dart';
import 'widgets.dart';

/// When something came out, as a date. Nothing if the feed does not say.
String released(int ms) {
  if (ms <= 0) return '';
  final date = DateTime.fromMillisecondsSinceEpoch(ms);
  return '${date.year}-${'${date.month}'.padLeft(2, '0')}-${'${date.day}'.padLeft(2, '0')}';
}

/// One line about an episode: its date, length and how far the listener is.
String _about(Account account, Episode episode) {
  // What was heard here and has not reached the server yet says more than what it sent.
  final here = account.progress.local(episodeKey(episode.id));
  final position = here != null && here.pending ? here.positionMs : episode.progress?.positionMs;
  final finished = here != null && here.pending ? here.finished : episode.progress?.finished;
  return [
    released(episode.publishedAt),
    if (episode.durationMs case final length?) clock(length),
    if (finished == true) 'Played' else if ((position ?? 0) > 0) '${clock(position!)} in',
  ].where((part) => part.isNotEmpty).join(' · ');
}

/// Podcasts the server follows, and episodes left part way.
class PodcastsScreen extends StatefulWidget {
  const PodcastsScreen({super.key, required this.account, required this.shown});
  final Account account;

  /// Whether this tab is the one on screen. What it shows is fetched again each time.
  final bool shown;

  @override
  State<PodcastsScreen> createState() => _PodcastsScreenState();
}

class _PodcastsScreenState extends State<PodcastsScreen> {
  List<Podcast>? _podcasts;
  List<EpisodeDetail> _started = [];
  String? _error;

  @override
  void initState() {
    super.initState();
    if (widget.shown) _load();
  }

  @override
  void didUpdateWidget(PodcastsScreen old) {
    super.didUpdateWidget(old);
    if (widget.shown && !old.shown) _load();
  }

  Future<void> _load() async {
    final api = widget.account.api;
    setState(() => _error = null);
    try {
      final podcasts = await api.get('/podcasts') as List;
      final started = await api.get('/podcasts/continue') as List;
      if (!mounted) return;
      setState(() {
        _podcasts = [for (final item in podcasts) Podcast.fromJson(item as Map<String, dynamic>)];
        _started = [for (final item in started) EpisodeDetail.fromJson(item as Map<String, dynamic>)];
      });
    } on ApiException catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      if (mounted) setState(() => _error = error.message);
    }
  }

  Future<void> _open(Widget screen) async {
    await Navigator.push(context, MaterialPageRoute<void>(builder: (_) => screen));
    if (mounted) await _load();
  }

  @override
  Widget build(BuildContext context) {
    final account = widget.account;
    final podcasts = _podcasts;
    final titles = Theme.of(context).textTheme;
    if (_error != null) {
      return Retry(message: '$_error\nEpisodes kept on this phone are under Downloads.', onRetry: _load);
    }
    if (podcasts == null) {
      return widget.shown ? const Center(child: CircularProgressIndicator()) : const SizedBox.shrink();
    }
    if (podcasts.isEmpty) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.all(24),
          child: Text(
            'There are no podcasts here yet. Add them in the web app.',
            textAlign: TextAlign.center,
          ),
        ),
      );
    }
    return RefreshIndicator(
      onRefresh: _load,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        children: [
          if (_started.isNotEmpty) ...[
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 16, 16, 0),
              child: Text('Continue listening', style: titles.titleMedium),
            ),
            for (final found in _started)
              ListTile(
                key: ValueKey('started-${found.episode.id}'),
                title: Text(found.episode.title),
                subtitle: Text('${found.podcastTitle} · ${_about(account, found.episode)}'),
                onTap: () => _open(EpisodeScreen(account: account, episodeId: found.episode.id)),
              ),
            const Divider(),
          ],
          for (final podcast in podcasts)
            ListTile(
              leading: SizedBox(
                width: 56,
                child: Cover(account: account, podcast: (id: podcast.id, version: podcast.coverVersion)),
              ),
              title: Text(podcast.title),
              subtitle: Text(
                [
                  if (podcast.author.isNotEmpty) podcast.author,
                  '${podcast.episodeCount} ${podcast.episodeCount == 1 ? 'episode' : 'episodes'}',
                ].join(' · '),
              ),
              onTap: () => _open(PodcastScreen(account: account, podcast: podcast)),
            ),
        ],
      ),
    );
  }
}

/// One podcast's episodes, newest first, a page at a time.
class PodcastScreen extends StatefulWidget {
  const PodcastScreen({super.key, required this.account, required this.podcast});
  final Account account;
  final Podcast podcast;

  @override
  State<PodcastScreen> createState() => _PodcastScreenState();
}

class _PodcastScreenState extends State<PodcastScreen> {
  List<Episode> _episodes = [];
  int _pages = 0;
  bool _more = true;
  bool _busy = false;
  String? _error;

  /// Which reading of the list the answer on its way belongs to.
  int _turn = 0;

  @override
  void initState() {
    super.initState();
    _next();
  }

  Future<void> _next() async {
    final turn = _turn;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final page = PodcastDetail.fromJson(
        await widget.account.api.get('/podcasts/${widget.podcast.id}', {'page': '$_pages'})
            as Map<String, dynamic>,
      );
      if (turn != _turn || !mounted) return;
      final had = {for (final episode in _episodes) episode.id};
      _episodes = [
        ..._episodes,
        for (final episode in page.episodes)
          if (!had.contains(episode.id)) episode,
      ];
      _pages++;
      _more = page.more;
    } on ApiException catch (error) {
      if (turn == _turn) _error = error.message;
    } on Unreachable catch (error) {
      if (turn == _turn) _error = error.message;
    }
    if (turn == _turn && mounted) setState(() => _busy = false);
  }

  Future<void> _open(Episode episode) async {
    await Navigator.push(
      context,
      MaterialPageRoute<void>(
        builder: (_) => EpisodeScreen(account: widget.account, episodeId: episode.id),
      ),
    );
    if (!mounted) return;
    // Read again, so that how far each one is stays true.
    _turn++;
    final pages = _pages;
    _episodes = [];
    _pages = 0;
    do {
      await _next();
    } while (mounted && _error == null && _more && _pages < pages);
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(widget.podcast.title)),
    bottomNavigationBar: SafeArea(child: MiniPlayer(account: widget.account)),
    body: ListView(
      children: [
        for (final episode in _episodes)
          ListTile(
            key: ValueKey(episode.id),
            title: Text(episode.title),
            subtitle: Text(_about(widget.account, episode)),
            onTap: () => _open(episode),
          ),
        if (_error != null)
          Retry(message: _error!, onRetry: _next)
        else if (_busy)
          const Padding(
            padding: EdgeInsets.all(24),
            child: Center(child: CircularProgressIndicator()),
          )
        else if (_more)
          Padding(
            padding: const EdgeInsets.all(16),
            child: OutlinedButton(onPressed: _next, child: const Text('Show more episodes')),
          )
        else if (_episodes.isEmpty)
          const Padding(
            padding: EdgeInsets.all(24),
            child: Center(child: Text('This podcast has no episodes.')),
          ),
      ],
    ),
  );
}

/// One episode: play it, line it up, keep it, and read its notes.
class EpisodeScreen extends StatefulWidget {
  const EpisodeScreen({super.key, required this.account, required this.episodeId});
  final Account account;
  final String episodeId;

  @override
  State<EpisodeScreen> createState() => _EpisodeScreenState();
}

class _EpisodeScreenState extends State<EpisodeScreen> {
  EpisodeDetail? _detail;
  String? _error;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() => _error = null);
    try {
      final found = EpisodeDetail.fromJson(
        await widget.account.api.get('/episodes/${widget.episodeId}') as Map<String, dynamic>,
      );
      if (mounted) setState(() => _detail = found);
    } on ApiException catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      final kept = widget.account.downloads.find(widget.episodeId)?.episode;
      if (!mounted) return;
      setState(() {
        _detail = kept;
        if (kept == null) _error = error.message;
      });
    }
  }

  Future<void> _play() async {
    await playEpisode(context, widget.account, _detail!);
    if (mounted) setState(() {});
  }

  void _queue() {
    final found = _detail!;
    final added = widget.account.queue.add(
      QueueItem(
        episode: true,
        id: found.episode.id,
        page: found.episode.podcastId,
        title: found.episode.title,
        by: found.podcastTitle,
      ),
    );
    say(context, added ? 'Added to the queue.' : 'The queue is full.');
  }

  @override
  Widget build(BuildContext context) {
    final found = _detail;
    final account = widget.account;
    final text = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(title: const Text('Episode')),
      bottomNavigationBar: SafeArea(child: MiniPlayer(account: account)),
      body: found == null
          ? (_error == null
                ? const Center(child: CircularProgressIndicator())
                : Retry(message: _error!, onRetry: _load))
          : ListView(
              padding: const EdgeInsets.all(16),
              children: [
                Text(found.episode.title, style: text.titleLarge),
                Text('${found.podcastTitle} · ${_about(account, found.episode)}'),
                if (found.episode.isVideo)
                  const Padding(
                    padding: EdgeInsets.only(top: 8),
                    child: Text('This episode is a video. Only its sound plays here.'),
                  ),
                const SizedBox(height: 16),
                FilledButton.icon(
                  key: const Key('play'),
                  onPressed: _play,
                  icon: const Icon(Icons.play_arrow),
                  label: const Text('Play'),
                ),
                const SizedBox(height: 8),
                OutlinedButton.icon(
                  key: const Key('queue-add'),
                  onPressed: _queue,
                  icon: const Icon(Icons.queue_music),
                  label: const Text('Add to queue'),
                ),
                DownloadControls(
                  account: account,
                  id: found.episode.id,
                  formats: [found.episode.format],
                  size: found.episode.size,
                  onDownload: () => account.downloads.downloadEpisode(found),
                ),
                const SizedBox(height: 16),
                // Plain text: nothing in a feed's notes is followed or loaded.
                for (final note in found.notes)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: Text(
                      note.kind == 'item' ? '• ${note.text}' : note.text,
                      style: note.kind == 'heading' ? text.titleMedium : null,
                    ),
                  ),
              ],
            ),
    );
  }
}

/// Plays an episode, from where it was left, and shows the player.
Future<void> playEpisode(BuildContext context, Account account, EpisodeDetail found) async {
  final player = account.player;
  if (player.current?.id == found.episode.id) {
    unawaited(player.play());
  } else {
    final cover = await account.covers.podcast(found.episode.podcastId, found.coverVersion);
    unawaited(player.open(NowPlaying.episode(found, cover: cover)));
  }
  if (context.mounted) {
    await Navigator.push(context, MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: account)));
  }
}
