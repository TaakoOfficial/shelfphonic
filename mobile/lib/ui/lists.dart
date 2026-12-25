import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../player/opener.dart';
import '../player/play_queue.dart';
import 'book_screen.dart';
import 'player_screen.dart';
import 'widgets.dart';

/// Says why something did not work, in words for the listener.
String whyNot(Object error) => switch (error) {
  Gone() => 'That is no longer available to your account.',
  Unreachable(:final message) => message,
  ApiException(:final message) => message,
  _ => 'That did not work.',
};

void say(BuildContext context, String text) =>
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));

BookList _list(Object? json) => BookList.fromJson(json as Map<String, dynamic>);

/// The play queue, then the playlists and collections of the server.
class ListsScreen extends StatefulWidget {
  const ListsScreen({super.key, required this.account, required this.shown});
  final Account account;

  /// Whether its tab is the one looked at.
  final bool shown;

  @override
  State<ListsScreen> createState() => _ListsScreenState();
}

class _ListsScreenState extends State<ListsScreen> {
  List<BookList>? _lists;
  String? _error;

  @override
  void initState() {
    super.initState();
    if (widget.shown) unawaited(_load());
  }

  // Lists change elsewhere: from a book's page, and on other devices.
  @override
  void didUpdateWidget(ListsScreen old) {
    super.didUpdateWidget(old);
    if (widget.shown && !old.shown) unawaited(_load());
  }

  Future<void> _load() async {
    try {
      final found = await widget.account.api.get('/lists') as List;
      _lists = [for (final item in found) _list(item)];
      _error = null;
    } on Exception catch (error) {
      _error = whyNot(error);
    }
    if (mounted) setState(() {});
  }

  Future<void> _open(Widget screen) async {
    await Navigator.push(context, MaterialPageRoute<void>(builder: (_) => screen));
    await _load();
  }

  @override
  Widget build(BuildContext context) {
    final lists = _lists;
    final titles = Theme.of(context).textTheme;
    Widget tile(BookList list) => ListTile(
      leading: Icon(list.collection ? Icons.collections_bookmark : Icons.playlist_play),
      title: Text(list.name),
      subtitle: Text('${list.editionIds.length} ${list.editionIds.length == 1 ? 'book' : 'books'}'),
      onTap: () => _open(ListScreen(account: widget.account, id: list.id, name: list.name)),
    );
    List<Widget> section(String title, bool collection) {
      final some = lists?.where((l) => l.collection == collection).toList() ?? const [];
      if (some.isEmpty) return const [];
      return [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 16, 16, 4),
          child: Text(title, style: titles.titleMedium),
        ),
        for (final list in some) tile(list),
      ];
    }

    return RefreshIndicator(
      onRefresh: _load,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        children: [
          ListenableBuilder(
            listenable: widget.account.queue,
            builder: (context, _) => ListTile(
              leading: const Icon(Icons.queue_music),
              title: const Text('Play queue'),
              subtitle: Text('${widget.account.queue.items.length} to play next, on this phone'),
              onTap: () => _open(QueueScreen(account: widget.account)),
            ),
          ),
          ...section('Playlists', false),
          ...section('Collections', true),
          if (_error != null)
            Retry(message: _error!, onRetry: () => unawaited(_load()))
          // No spinner while hidden: it would run for nothing.
          else if (lists == null && widget.shown)
            const Padding(
              padding: EdgeInsets.all(24),
              child: Center(child: CircularProgressIndicator()),
            )
          else if (lists != null && lists.isEmpty)
            const Padding(
              padding: EdgeInsets.all(24),
              child: Text('No playlists or collections yet. Add a book to a playlist from its page.'),
            ),
        ],
      ),
    );
  }
}

/// One playlist or collection.
class ListScreen extends StatefulWidget {
  const ListScreen({super.key, required this.account, required this.id, required this.name});
  final Account account;
  final String id;
  final String name;

  @override
  State<ListScreen> createState() => _ListScreenState();
}

class _ListScreenState extends State<ListScreen> {
  BookList? _found;
  String? _error;

  String get _path => '/lists/${widget.id}';

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    try {
      _found = _list(await widget.account.api.get(_path));
      _error = null;
    } on Exception catch (error) {
      _error = whyNot(error);
    }
    if (mounted) setState(() {});
  }

  /// Changes the list on the server, which answers with what it now holds.
  Future<void> _change(Future<Object?> Function() change) async {
    try {
      _found = _list(await change());
    } on Exception catch (error) {
      if (mounted) say(context, whyNot(error));
    }
    if (mounted) setState(() {});
  }

  Future<void> _play(BookList list, ListEntry from) async {
    final playable = [
      for (final entry in list.entries)
        if (entry.playable) entry,
    ];
    try {
      await widget.account.continuation.playList([
        for (final entry in playable) (workId: entry.work.id, editionId: entry.editionId),
      ], playable.indexOf(from));
    } on Exception catch (error) {
      if (mounted) say(context, whyNot(error));
      return;
    }
    if (mounted) {
      await Navigator.push(
        context,
        MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: widget.account)),
      );
    }
  }

  /// Swaps an entry with the one shown before or after it. Entries this account can't see
  /// keep their places.
  Future<void> _move(BookList list, int shown, int by) async {
    final ids = [...list.editionIds];
    final from = ids.indexOf(list.entries[shown].editionId);
    final to = ids.indexOf(list.entries[shown + by].editionId);
    if (from < 0 || to < 0) return;
    final moved = ids[from];
    ids[from] = ids[to];
    ids[to] = moved;
    await _change(() => widget.account.api.patch(_path, {'edition_ids': ids}));
  }

  Future<void> _rename(BookList list) async {
    final name = await showDialog<String>(
      context: context,
      builder: (context) => _NameDialog(title: 'Rename', initial: list.name),
    );
    if (name != null) await _change(() => widget.account.api.patch(_path, {'name': name}));
  }

  Future<void> _delete(BookList list) async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Delete ${list.name}?'),
        content: const Text('The books stay in the library.'),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
          TextButton(onPressed: () => Navigator.pop(context, true), child: const Text('Delete')),
        ],
      ),
    );
    if (sure != true) return;
    try {
      await widget.account.api.delete(_path);
      if (mounted) Navigator.pop(context);
    } on Exception catch (error) {
      if (mounted) say(context, whyNot(error));
    }
  }

  @override
  Widget build(BuildContext context) {
    final list = _found;
    // A playlist that is shown is your own; a collection is everyone's.
    final editable = list != null && (!list.collection || widget.account.me.canEdit);
    final first = list?.entries.where((e) => e.playable).firstOrNull;
    return Scaffold(
      appBar: AppBar(
        title: Text(list?.name ?? widget.name),
        actions: [
          if (editable) ...[
            IconButton(tooltip: 'Rename', icon: const Icon(Icons.edit), onPressed: () => _rename(list)),
            IconButton(
              tooltip: 'Delete',
              icon: const Icon(Icons.delete_outline),
              onPressed: () => _delete(list),
            ),
          ],
        ],
      ),
      bottomNavigationBar: SafeArea(child: MiniPlayer(account: widget.account)),
      body: list == null
          ? _error == null
                ? const Center(child: CircularProgressIndicator())
                : Retry(message: _error!, onRetry: () => unawaited(_load()))
          : ListView(
              children: [
                if (list.description?.isNotEmpty ?? false)
                  Padding(padding: const EdgeInsets.all(16), child: Text(list.description!)),
                if (first != null)
                  Padding(
                    padding: const EdgeInsets.all(16),
                    child: FilledButton.icon(
                      key: const Key('play-list'),
                      onPressed: () => _play(list, first),
                      icon: const Icon(Icons.play_arrow),
                      label: const Text('Play from the start'),
                    ),
                  ),
                if (list.entries.isEmpty)
                  const Padding(padding: EdgeInsets.all(24), child: Text('This list is empty.')),
                for (final (i, entry) in list.entries.indexed)
                  ListTile(
                    leading: SizedBox(
                      width: 48,
                      child: Cover(account: widget.account, work: entry.work),
                    ),
                    title: Text(entry.work.title),
                    subtitle: Text(
                      entry.available ? entry.work.authors.join(', ') : 'Missing from the server',
                    ),
                    onTap: entry.playable
                        ? () => _play(list, entry)
                        : () => Navigator.push(
                            context,
                            MaterialPageRoute<void>(
                              builder: (_) => BookScreen(account: widget.account, work: entry.work),
                            ),
                          ),
                    trailing: !entry.playable && !editable
                        ? null
                        : PopupMenuButton<String>(
                            tooltip: 'More',
                            onSelected: (choice) => switch (choice) {
                              'queue' => say(
                                context,
                                widget.account.queue.add(
                                      QueueItem(
                                        episode: false,
                                        id: entry.editionId,
                                        page: entry.work.id,
                                        title: entry.work.title,
                                        by: entry.work.authors.join(', '),
                                      ),
                                    )
                                    ? 'Added to the queue.'
                                    : 'The queue is full.',
                              ),
                              'up' => unawaited(_move(list, i, -1)),
                              'down' => unawaited(_move(list, i, 1)),
                              _ => unawaited(
                                _change(() async {
                                  await widget.account.api.delete('$_path/items/${entry.editionId}');
                                  return widget.account.api.get(_path);
                                }),
                              ),
                            },
                            itemBuilder: (_) => [
                              if (entry.playable)
                                const PopupMenuItem(value: 'queue', child: Text('Add to queue')),
                              if (editable && i > 0) const PopupMenuItem(value: 'up', child: Text('Move up')),
                              if (editable && i < list.entries.length - 1)
                                const PopupMenuItem(value: 'down', child: Text('Move down')),
                              if (editable)
                                const PopupMenuItem(value: 'remove', child: Text('Remove from this list')),
                            ],
                          ),
                  ),
              ],
            ),
    );
  }
}

class _NameDialog extends StatefulWidget {
  const _NameDialog({required this.title, this.initial = ''});
  final String title;
  final String initial;

  @override
  State<_NameDialog> createState() => _NameDialogState();
}

class _NameDialogState extends State<_NameDialog> {
  late final _name = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  void _done() {
    if (_name.text.trim().isNotEmpty) Navigator.pop(context, _name.text.trim());
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.title),
    content: TextField(
      key: const Key('list-name'),
      controller: _name,
      autofocus: true,
      maxLength: 200,
      decoration: const InputDecoration(labelText: 'Name', counterText: ''),
      onSubmitted: (_) => _done(),
    ),
    actions: [
      TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
      TextButton(onPressed: _done, child: const Text('Save')),
    ],
  );
}

/// Asks which list of the book's library to add an edition to, or makes a new playlist.
Future<void> addToList(BuildContext context, Account account, WorkSummary work, String editionId) async {
  try {
    final library = work.libraryId;
    if (library == null) return;
    final found = await account.api.get('/lists', {'library': library}) as List;
    final lists = [for (final item in found) _list(item)]
        .where((l) => !l.collection || account.me.canEdit)
        .toList();
    if (!context.mounted) return;
    final chosen = await showDialog<Object>(
      context: context,
      builder: (context) => SimpleDialog(
        title: const Text('Add to a list'),
        children: [
          for (final list in lists)
            SimpleDialogOption(
              onPressed: () => Navigator.pop(context, list),
              child: Text(list.collection ? '${list.name} (collection)' : list.name),
            ),
          SimpleDialogOption(
            onPressed: () => Navigator.pop(context, 'new'),
            child: const Text('New playlist…'),
          ),
        ],
      ),
    );
    if (chosen == null || !context.mounted) return;
    if (chosen is BookList) {
      await account.api.post('/lists/${chosen.id}/items', {
        'edition_ids': [editionId],
      });
      if (context.mounted) say(context, 'Added to ${chosen.name}.');
    } else {
      final name = await showDialog<String>(
        context: context,
        builder: (context) => const _NameDialog(title: 'New playlist'),
      );
      if (name == null) return;
      await account.api.post('/lists', {
        'library_id': library,
        'kind': 'playlist',
        'name': name,
        'edition_ids': [editionId],
      });
      if (context.mounted) say(context, 'Added to $name.');
    }
  } on Exception catch (error) {
    if (context.mounted) say(context, whyNot(error));
  }
}

/// What is lined up to play next.
class QueueScreen extends StatelessWidget {
  const QueueScreen({super.key, required this.account});
  final Account account;

  Future<void> _play(BuildContext context, QueueItem item) async {
    try {
      final opener = account.continuation.opener;
      final next = item.episode ? await opener.episode(item.id) : await opener.book(item.page, item.id);
      unawaited(account.player.open(next));
    } on Exception catch (error) {
      if (error is Gone) account.queue.remove(item.id);
      if (context.mounted) say(context, whyNot(error));
      return;
    }
    if (context.mounted) {
      await Navigator.push(context, MaterialPageRoute<void>(builder: (_) => PlayerScreen(account: account)));
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.queue,
    builder: (context, _) {
      final queue = account.queue;
      final items = queue.items;
      return Scaffold(
        appBar: AppBar(
          title: const Text('Play queue'),
          actions: [if (items.isNotEmpty) TextButton(onPressed: queue.clear, child: const Text('Clear'))],
        ),
        bottomNavigationBar: SafeArea(child: MiniPlayer(account: account)),
        body: items.isEmpty
            ? const Padding(
                padding: EdgeInsets.all(24),
                child: Text('Nothing is waiting. What is added here plays when the current one ends.'),
              )
            : ListView(
                children: [
                  for (final (i, item) in items.indexed)
                    ListTile(
                      key: ValueKey(item.id),
                      title: Text(item.title),
                      subtitle: Text(item.by),
                      onTap: () => _play(context, item),
                      trailing: PopupMenuButton<String>(
                        tooltip: 'More',
                        onSelected: (choice) => switch (choice) {
                          'up' => queue.move(item.id, -1),
                          'down' => queue.move(item.id, 1),
                          _ => queue.remove(item.id),
                        },
                        itemBuilder: (_) => [
                          if (i > 0) const PopupMenuItem(value: 'up', child: Text('Move up')),
                          if (i < items.length - 1)
                            const PopupMenuItem(value: 'down', child: Text('Move down')),
                          const PopupMenuItem(value: 'remove', child: Text('Remove from the queue')),
                        ],
                      ),
                    ),
                ],
              ),
      );
    },
  );
}
