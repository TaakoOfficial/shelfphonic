import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import 'book_screen.dart';
import 'widgets.dart';

const _pageSize = 30;

class LibraryScreen extends StatefulWidget {
  const LibraryScreen({super.key, required this.account});
  final Account account;

  @override
  State<LibraryScreen> createState() => _LibraryScreenState();
}

class _LibraryScreenState extends State<LibraryScreen> {
  final _scroll = ScrollController();
  final _search = TextEditingController();
  Timer? _typing;
  List<Library> _libraries = [];
  List<WorkSummary> _continue = [];
  List<WorkSummary> _works = [];
  String? _library;
  int _total = 0;
  int _page = 0;
  bool _busy = false;
  String? _error;

  /// Which search the answer on its way belongs to.
  int _turn = 0;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_fill);
    _reload();
  }

  @override
  void dispose() {
    _typing?.cancel();
    _scroll.dispose();
    _search.dispose();
    super.dispose();
  }

  Future<WorkPage> _fetch(Map<String, String> query) async => WorkPage.fromJson(
    await widget.account.api.get('/works', {...query, 'library': ?_library}) as Map<String, dynamic>,
  );

  Future<void> _reload() async {
    final turn = ++_turn;
    setState(() {
      _busy = true;
      _error = null;
      _works = [];
      _page = 0;
      _total = 0;
    });
    try {
      final libraries = await widget.account.api.get('/libraries') as List;
      final started = await _fetch({
        'progress': 'started',
        'kind': 'audiobook',
        'sort': 'listened',
        'order': 'desc',
        'page_size': '10',
      });
      if (turn != _turn || !mounted) return;
      _libraries = [for (final item in libraries) Library.fromJson(item as Map<String, dynamic>)];
      _continue = started.items;
      if (!_libraries.any((l) => l.id == _library)) _library = null;
    } on ApiException catch (error) {
      if (turn == _turn) _error = error.message;
    } on Unreachable catch (error) {
      if (turn == _turn) _error = error.message;
    }
    if (turn != _turn || !mounted) return;
    _busy = false;
    if (_error == null) {
      await _more();
    } else {
      setState(() {});
    }
  }

  Future<void> _more() async {
    if (_busy) return;
    final turn = _turn;
    final words = _search.text.trim();
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final page = await _fetch({
        if (words.isNotEmpty) 'q': words,
        'page': '${_page + 1}',
        'page_size': '$_pageSize',
      });
      if (turn != _turn) return;
      _works = [..._works, ...page.items];
      _total = page.items.isEmpty ? _works.length : page.total;
      _page++;
    } on ApiException catch (error) {
      if (turn == _turn) _error = error.message;
    } on Unreachable catch (error) {
      if (turn == _turn) _error = error.message;
    }
    if (turn != _turn || !mounted) return;
    setState(() => _busy = false);
    // A large screen may show the whole page without being able to scroll.
    WidgetsBinding.instance.addPostFrameCallback((_) => _fill());
  }

  void _fill() {
    if (mounted &&
        _scroll.hasClients &&
        _scroll.position.extentAfter < 600 &&
        _works.length < _total &&
        _error == null) {
      _more();
    }
  }

  void _open(WorkSummary work) {
    Navigator.push(
      context,
      MaterialPageRoute<void>(
        builder: (_) => BookScreen(account: widget.account, work: work),
      ),
    ).then((_) {
      if (mounted && _search.text.isEmpty) _refreshContinue();
    });
  }

  Future<void> _refreshContinue() async {
    try {
      final started = await _fetch({
        'progress': 'started',
        'kind': 'audiobook',
        'sort': 'listened',
        'order': 'desc',
        'page_size': '10',
      });
      if (mounted) setState(() => _continue = started.items);
    } on ApiException {
      // What is shown stays.
    } on Unreachable {
      // Likewise.
    }
  }

  @override
  Widget build(BuildContext context) {
    final titles = Theme.of(context).textTheme;
    final searching = _search.text.trim().isNotEmpty;
    return RefreshIndicator(
      onRefresh: _reload,
      child: CustomScrollView(
        controller: _scroll,
        physics: const AlwaysScrollableScrollPhysics(),
        slivers: [
          SliverPadding(
            padding: const EdgeInsets.all(16),
            sliver: SliverList.list(
              children: [
                TextField(
                  key: const Key('search'),
                  controller: _search,
                  textInputAction: TextInputAction.search,
                  decoration: const InputDecoration(prefixIcon: Icon(Icons.search), hintText: 'Search books'),
                  onChanged: (_) {
                    _typing?.cancel();
                    _typing = Timer(const Duration(milliseconds: 350), _reload);
                  },
                ),
                if (_libraries.length > 1) ...[
                  const SizedBox(height: 8),
                  DropdownButton<String?>(
                    value: _library,
                    isExpanded: true,
                    items: [
                      const DropdownMenuItem(value: null, child: Text('All libraries')),
                      for (final library in _libraries)
                        DropdownMenuItem(value: library.id, child: Text(library.name)),
                    ],
                    onChanged: (value) {
                      _library = value;
                      _reload();
                    },
                  ),
                ],
              ],
            ),
          ),
          if (!searching && _continue.isNotEmpty) ...[
            SliverPadding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              sliver: SliverToBoxAdapter(child: Text('Continue listening', style: titles.titleMedium)),
            ),
            SliverToBoxAdapter(
              child: SizedBox(
                height: 190,
                child: ListView.separated(
                  scrollDirection: Axis.horizontal,
                  padding: const EdgeInsets.all(16),
                  itemCount: _continue.length,
                  separatorBuilder: (_, _) => const SizedBox(width: 12),
                  itemBuilder: (_, i) => SizedBox(width: 120, child: _tile(_continue[i])),
                ),
              ),
            ),
          ],
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            sliver: SliverGrid.builder(
              gridDelegate: const SliverGridDelegateWithMaxCrossAxisExtent(
                maxCrossAxisExtent: 180,
                mainAxisSpacing: 12,
                crossAxisSpacing: 12,
                childAspectRatio: 0.7,
              ),
              itemCount: _works.length,
              itemBuilder: (_, i) => _tile(_works[i]),
            ),
          ),
          SliverToBoxAdapter(
            child: _error != null
                ? Retry(
                    message: '$_error\nBooks kept on this phone are under Downloads.',
                    onRetry: _works.isEmpty ? _reload : _more,
                  )
                : _busy
                ? const Padding(
                    padding: EdgeInsets.all(24),
                    child: Center(child: CircularProgressIndicator()),
                  )
                : _works.isEmpty
                ? Padding(
                    padding: const EdgeInsets.all(24),
                    child: Center(
                      child: Text(searching ? 'No books found.' : 'There are no books here yet.'),
                    ),
                  )
                : const SizedBox(height: 24),
          ),
        ],
      ),
    );
  }

  Widget _tile(WorkSummary work) => InkWell(
    onTap: () => _open(work),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Flexible(
          child: Cover(account: widget.account, work: work),
        ),
        const SizedBox(height: 4),
        Text(work.title, maxLines: 1, overflow: TextOverflow.ellipsis),
        Text(
          work.authors.join(', '),
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: Theme.of(context).textTheme.bodySmall,
        ),
      ],
    ),
  );
}
