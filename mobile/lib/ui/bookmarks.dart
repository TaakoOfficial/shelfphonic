import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import 'widgets.dart';

/// The bookmarks of one recording, which are on the server and need a connection. A new one
/// marks where the listener was when this was opened.
class BookmarksSheet extends StatefulWidget {
  const BookmarksSheet({super.key, required this.account, required this.editionId, required this.atMs});
  final Account account;
  final String editionId;
  final int atMs;

  static Future<void> show(BuildContext context, Account account, String editionId, int atMs) =>
      showModalBottomSheet<void>(
        context: context,
        isScrollControlled: true,
        useSafeArea: true,
        builder: (context) => Padding(
          // Above the keyboard.
          padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
          child: BookmarksSheet(account: account, editionId: editionId, atMs: atMs),
        ),
      );

  @override
  State<BookmarksSheet> createState() => _BookmarksSheetState();
}

class _BookmarksSheetState extends State<BookmarksSheet> {
  final _name = TextEditingController();
  List<Bookmark>? _marks;
  String? _error;
  bool _busy = false;

  String get _path => '/editions/${widget.editionId}/bookmarks';

  @override
  void initState() {
    super.initState();
    unawaited(_run(() async {}));
  }

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  /// Does something and then reads the list again.
  Future<void> _run(Future<void> Function() change) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await change();
      final found = await widget.account.api.get(_path) as List;
      _marks = [for (final item in found) Bookmark.fromJson(item as Map<String, dynamic>)];
    } on ApiException catch (error) {
      _error = error.message;
    } on Unreachable catch (error) {
      _error = 'Bookmarks need a connection. ${error.message}';
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _add() => _run(() async {
    final title = _name.text.trim();
    await widget.account.api.put('$_path/${widget.atMs ~/ 1000}', {'title': title});
    _name.clear();
  });

  @override
  Widget build(BuildContext context) {
    final marks = _marks;
    final player = widget.account.player;
    return ListView(
      shrinkWrap: true,
      padding: const EdgeInsets.all(16),
      children: [
        Text('Bookmarks', style: Theme.of(context).textTheme.titleMedium),
        Row(
          children: [
            Expanded(
              child: TextField(
                key: const Key('bookmark-name'),
                controller: _name,
                maxLength: 500,
                decoration: InputDecoration(labelText: 'Name, at ${clock(widget.atMs)}', counterText: ''),
                onSubmitted: (_) => _add(),
              ),
            ),
            const SizedBox(width: 8),
            FilledButton(
              key: const Key('bookmark-add'),
              onPressed: _busy ? null : _add,
              child: const Text('Add'),
            ),
          ],
        ),
        if (_error != null)
          Padding(
            padding: const EdgeInsets.only(top: 8),
            child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
          ),
        if (_busy) const Padding(padding: EdgeInsets.only(top: 8), child: LinearProgressIndicator()),
        if (marks != null && marks.isEmpty)
          const Padding(padding: EdgeInsets.only(top: 16), child: Text('No bookmarks in this book yet.')),
        for (final mark in marks ?? const <Bookmark>[])
          ListTile(
            contentPadding: EdgeInsets.zero,
            title: Text(mark.title.isEmpty ? 'Bookmark' : mark.title),
            subtitle: Text(clock(mark.seconds * 1000)),
            onTap: () {
              // Only if this is still the book that is open.
              if (player.current?.id == widget.editionId) unawaited(player.seek(mark.seconds * 1000));
              Navigator.pop(context);
            },
            trailing: IconButton(
              tooltip: 'Delete bookmark',
              icon: const Icon(Icons.delete_outline),
              onPressed: _busy ? null : () => _run(() => widget.account.api.delete('$_path/${mark.seconds}')),
            ),
          ),
      ],
    );
  }
}
