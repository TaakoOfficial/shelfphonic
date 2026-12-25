import 'dart:async';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:flutter/gestures.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pdfx/pdfx.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart' hide Chapter;
import '../data/json_file.dart';
import '../reader/book.dart';
import '../reader/chapter.dart';
import '../reader/location.dart';
import '../reader/reading_sync.dart';
import 'bounded_image.dart';
import 'widgets.dart';

/// How long after the listener stops moving their place is kept.
const _settle = Duration(seconds: 2);

/// Reads an ebook: EPUB and the formats the server turns into the same shape, PDF, and
/// comics. A kept book needs no connection.
class ReaderScreen extends StatefulWidget {
  const ReaderScreen({super.key, required this.account, required this.work, required this.edition});
  final Account account;
  final WorkDetail work;
  final Edition edition;

  @override
  State<ReaderScreen> createState() => _ReaderScreenState();
}

class _ReaderScreenState extends State<ReaderScreen> with WidgetsBindingObserver {
  late final _source = BookSource(
    api: widget.account.api,
    editionId: widget.edition.id,
    kept: (part) => widget.account.downloads.fileFor(widget.edition.id, part),
  );
  // A name of its own: a reader just closed may still be letting go of one for this book.
  late final _scratch = File(
    '${widget.account.directory.path}/reading/${widget.edition.id}-${Random().nextInt(1 << 32)}.pdf',
  );

  BookOutline? _book;
  String? _location;
  String? _error;

  /// Where the reader has moved to and not yet been written down.
  ({String location, double fraction})? _moved;
  Timer? _saving;

  /// Whether the person is being asked which place to carry on from.
  bool _asking = false;

  /// Counted up to open the book afresh at another place.
  int _jumps = 0;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _load();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _save();
    try {
      if (_scratch.existsSync()) _scratch.deleteSync();
    } on FileSystemException {
      // Cleared when the account is next opened.
    }
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _save();
  }

  Future<void> _load() async {
    setState(() => _error = null);
    try {
      final book = await _source.outline();
      final reading = widget.account.reading;
      final id = widget.edition.id;
      // A slow network must not hold up a book that is on the phone.
      final place = await reading.open(id, onElsewhere: _elsewhere);
      if (!mounted) return;
      setState(() {
        _book = book;
        // A finished book starts again.
        _location = place == null || place.finished ? null : place.location;
      });
      final other = reading.conflict(id);
      if (other != null) _elsewhere(other);
    } on ApiException catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      if (mounted) setState(() => _error = '${error.message}\nA downloaded book can be read without one.');
    } on Exception {
      if (mounted) setState(() => _error = "The book's contents could not be read.");
    }
  }

  void _at(String location, double fraction) {
    _moved = (location: location, fraction: fraction);
    _saving?.cancel();
    _saving = Timer(_settle, _save);
  }

  void _save() {
    _saving?.cancel();
    final moved = _moved;
    _moved = null;
    if (moved != null) {
      final reading = widget.account.reading;
      unawaited(
        reading.record(widget.edition.id, moved.location, moved.fraction).then((_) {
          final other = reading.conflict(widget.edition.id);
          if (other != null) _elsewhere(other);
        }),
      );
    }
  }

  /// The server has another place than the one read from here.
  Future<void> _elsewhere(ReadingPlace theirs) async {
    if (!mounted || _asking) return;
    _asking = true;
    final take = await showDialog<bool>(
      context: context,
      builder: (dialog) => AlertDialog(
        title: const Text('Read elsewhere'),
        content: Text(
          'Your account has this book at ${(theirs.fraction * 100).round()}%, '
          'which this phone did not know.',
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(dialog, false), child: const Text('Stay here')),
          FilledButton(
            onPressed: () => Navigator.pop(dialog, true),
            child: Text('Go to ${(theirs.fraction * 100).round()}%'),
          ),
        ],
      ),
    );
    _asking = false;
    // Put aside without an answer: asked again when the book is next opened.
    if (take == null || !mounted) return;
    final reading = widget.account.reading;
    if (!take) {
      _save();
      await reading.keepMine(widget.edition.id);
      return;
    }
    _saving?.cancel();
    _moved = null;
    reading.takeTheirs(widget.edition.id, theirs);
    setState(() {
      _location = theirs.finished ? null : theirs.location;
      _jumps++;
    });
  }

  @override
  Widget build(BuildContext context) {
    final book = _book;
    final title = widget.work.summary.title;
    if (book == null) {
      return Scaffold(
        appBar: AppBar(title: Text(title)),
        body: _error == null
            ? const Center(child: CircularProgressIndicator())
            : Retry(message: _error!, onRetry: _load),
      );
    }
    final here = ValueKey(_jumps);
    return switch (book.format) {
      'epub' => _EpubReader(
        key: here,
        account: widget.account,
        title: title,
        book: book,
        source: _source,
        location: _location,
        onMoved: _at,
      ),
      'comic' => _Pages(
        key: here,
        title: title,
        pages: book.pages,
        location: _location,
        rightToLeft: book.rightToLeft,
        picture: _source.page,
        onMoved: _at,
      ),
      _ => _Pdf(key: here, title: title, file: _pdf, location: _location, onMoved: _at),
    };
  }

  Future<File> _pdf() async {
    if (_scratch.existsSync()) return _scratch;
    final file = await _source.file(_scratch, wanted: () => mounted);
    // Closed while it was arriving, so nothing else will remove it.
    if (!mounted && file.path == _scratch.path) file.deleteSync();
    return file;
  }
}

typedef _Moved = void Function(String location, double fraction);

class _EpubReader extends StatefulWidget {
  const _EpubReader({
    super.key,
    required this.account,
    required this.title,
    required this.book,
    required this.source,
    required this.location,
    required this.onMoved,
  });
  final Account account;
  final String title;
  final BookOutline book;
  final BookSource source;
  final String? location;
  final _Moved onMoved;

  @override
  State<_EpubReader> createState() => _EpubReaderState();
}

class _EpubReaderState extends State<_EpubReader> {
  Chapter? _chapter;
  int _number = 0;

  /// The block shown at the top when the chapter opens.
  int _first = 0;
  String? _error;
  double _fraction = 0;

  /// How large the text is, against the phone's own size.
  late final _settings = JsonFile(File('${widget.account.directory.path}/reader.json'));
  late double _scale = (_settings.read()['text'] as num?)?.toDouble() ?? 1;
  final _view = GlobalKey();

  /// Every chapter opens at its own place, never where the last one was scrolled to.
  final _scroll = ScrollController(keepScrollOffset: false);
  final _keys = <int, GlobalKey>{};

  late final _pictures = Pictures(widget.source.picture);
  int _turn = 0;

  @override
  void initState() {
    super.initState();
    final target = epubTarget(widget.location, widget.book.sizes);
    _show(target.chapter, offset: target.offset, within: target.within);
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  /// Opens a chapter at a character, a fraction of it, or an element in it.
  Future<void> _show(int number, {int offset = 0, double? within, String? anchor, bool moved = false}) async {
    final chapters = widget.book.chapters;
    if (chapters.isEmpty) {
      setState(() => _error = 'This book has no chapters.');
      return;
    }
    final at = number.clamp(0, chapters.length - 1);
    final turn = ++_turn;
    _pictures.clear();
    setState(() {
      _chapter = null;
      _number = at;
      _error = null;
    });
    try {
      final bytes = await widget.source.resource(chapters[at].path);
      if (bytes.length > longestChapter) {
        throw const FormatException();
      }
      final chapter = await readChapter(bytes, chapters[at].path);
      if (turn != _turn || !mounted) return;
      final from = within == null ? offset : (within * chapter.length).round();
      final first = (anchor == null ? null : chapter.blockOf(anchor)) ?? chapter.blockAt(from);
      _keys.clear();
      setState(() {
        _chapter = chapter;
        _first = first;
      });
      _place(first, moved: moved);
    } on FormatException {
      if (turn == _turn && mounted) setState(() => _error = 'This chapter is too large or tangled to show.');
    } on ApiException catch (error) {
      if (turn == _turn && mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      if (turn == _turn && mounted) setState(() => _error = error.message);
    } on FileSystemException {
      if (turn == _turn && mounted) setState(() => _error = 'The kept copy could not be read.');
    }
  }

  /// Takes the block at the top as where the reader is. [end] once nothing is left to see.
  void _place(int block, {required bool moved, bool end = false}) {
    final chapter = _chapter!;
    final offset = chapter.blocks.isEmpty ? 0 : chapter.blocks[block].offset;
    final within = end ? 1.0 : (chapter.length == 0 ? 0.0 : offset / chapter.length);
    final fraction = epubFraction(widget.book.sizes, _number, within);
    setState(() => _fraction = fraction);
    if (moved) widget.onMoved('$_number:$offset', fraction);
  }

  bool _scrolled(ScrollEndNotification notification) {
    // The scroll has ended but may not be laid out yet.
    final atEnd = notification.metrics.extentAfter < 8;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _look(atEnd);
    });
    WidgetsBinding.instance.scheduleFrame();
    return false;
  }

  /// Finds the block at the top of the screen.
  void _look(bool atEnd) {
    final view = _view.currentContext?.findRenderObject() as RenderBox?;
    if (view == null || _chapter == null) return;
    final top = view.localToGlobal(Offset.zero).dy;
    int? found;
    for (final entry in _keys.entries) {
      final box = entry.value.currentContext?.findRenderObject() as RenderBox?;
      if (box == null || !box.attached) continue;
      if (box.localToGlobal(Offset.zero).dy + box.size.height > top + 8 &&
          (found == null || entry.key < found)) {
        found = entry.key;
      }
    }
    if (found != null) {
      _place(found, moved: true, end: atEnd && _number == widget.book.chapters.length - 1);
    }
  }

  void _follow(({String path, String anchor}) link) {
    final number = widget.book.chapters.indexWhere((chapter) => chapter.path == link.path);
    if (number < 0) return;
    _show(number, anchor: link.anchor.isEmpty ? null : link.anchor, moved: true);
  }

  void _contents() {
    showModalBottomSheet<void>(
      context: context,
      builder: (sheet) => ListView(
        children: [
          for (final heading in widget.book.contents)
            ListTile(
              contentPadding: EdgeInsets.only(left: 16 + 16.0 * heading.depth.clamp(0, 4), right: 16),
              title: Text(heading.title),
              onTap: () {
                Navigator.pop(sheet);
                _show(heading.chapter, anchor: heading.anchor, moved: true);
              },
            ),
        ],
      ),
    );
  }

  void _resize(double by) {
    setState(() => _scale = (_scale + by).clamp(0.8, 2.0));
    _settings.write({'text': _scale});
  }

  Widget _block(int i) {
    final block = _chapter!.blocks[i];
    return KeyedSubtree(
      key: _keys.putIfAbsent(i, GlobalKey.new),
      child: _BlockView(
        block: block,
        onLink: _follow,
        picture: block.image == null ? null : () => _pictures.get(block.image!),
      ),
    );
  }

  Widget _body() {
    if (_error != null) return Retry(message: _error!, onRetry: () => _show(_number));
    final chapter = _chapter;
    if (chapter == null) return const Center(child: CircularProgressIndicator());
    const here = ValueKey('here');
    final last = _number == widget.book.chapters.length - 1;
    return NotificationListener<ScrollEndNotification>(
      onNotification: _scrolled,
      child: MediaQuery(
        data: MediaQuery.of(
          context,
        ).copyWith(textScaler: TextScaler.linear(MediaQuery.textScalerOf(context).scale(16) / 16 * _scale)),
        // What comes before the opening block is above it, so the chapter opens right there.
        child: SizedBox.expand(
          key: _view,
          child: CustomScrollView(
            key: ValueKey(_turn),
            controller: _scroll,
            center: here,
            slivers: [
              SliverList.builder(itemCount: _first, itemBuilder: (_, i) => _block(_first - 1 - i)),
              SliverList.builder(
                key: here,
                itemCount: chapter.blocks.length - _first,
                itemBuilder: (_, i) => _block(_first + i),
              ),
              SliverToBoxAdapter(
                child: Padding(
                  padding: const EdgeInsets.all(24),
                  child: last
                      ? const Text('The end.', textAlign: TextAlign.center)
                      : OutlinedButton(
                          onPressed: () => _show(_number + 1, moved: true),
                          child: const Text('Next chapter'),
                        ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(
      title: Text(widget.title),
      actions: [
        IconButton(
          tooltip: 'Smaller text',
          onPressed: () => _resize(-0.1),
          icon: const Icon(Icons.text_decrease),
        ),
        IconButton(
          tooltip: 'Larger text',
          onPressed: () => _resize(0.1),
          icon: const Icon(Icons.text_increase),
        ),
        if (widget.book.contents.isNotEmpty)
          IconButton(tooltip: 'Contents', onPressed: _contents, icon: const Icon(Icons.toc)),
      ],
    ),
    body: SafeArea(child: _body()),
    bottomNavigationBar: SafeArea(
      child: Row(
        children: [
          IconButton(
            tooltip: 'Previous chapter',
            onPressed: _number > 0 ? () => _show(_number - 1, moved: true) : null,
            icon: const Icon(Icons.chevron_left),
          ),
          Expanded(child: Text('${(_fraction * 100).round()}%', textAlign: TextAlign.center)),
          IconButton(
            tooltip: 'Next chapter',
            onPressed: _number < widget.book.chapters.length - 1
                ? () => _show(_number + 1, moved: true)
                : null,
            icon: const Icon(Icons.chevron_right),
          ),
        ],
      ),
    ),
  );
}

/// One paragraph, heading or picture.
class _BlockView extends StatefulWidget {
  const _BlockView({required this.block, required this.onLink, required this.picture});
  final Block block;
  final void Function(({String path, String anchor})) onLink;
  final Future<Uint8List> Function()? picture;

  @override
  State<_BlockView> createState() => _BlockViewState();
}

class _BlockViewState extends State<_BlockView> {
  final _taps = <TapGestureRecognizer>[];

  /// Asked for once, so that a picture let go of elsewhere stays while it is shown.
  late final Future<Uint8List>? _picture = widget.picture?.call();
  ImageProvider? _image;

  void _forget() {
    for (final tap in _taps) {
      tap.dispose();
    }
    _taps.clear();
  }

  @override
  void dispose() {
    _forget();
    // Flutter's cache of drawn pictures would otherwise keep the bytes too.
    _image?.evict();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    _forget();
    final block = widget.block;
    final theme = Theme.of(context);
    final padding = EdgeInsets.fromLTRB(20 + 16.0 * block.indent.clamp(0, 6), 6, 20, 6);
    if (block.rule) return Padding(padding: padding, child: const Divider());
    if (widget.picture != null) {
      final missing = Text(block.alt.isEmpty ? '[picture]' : '[${block.alt}]', textAlign: TextAlign.center);
      return Padding(
        padding: padding,
        child: FutureBuilder(
          future: _picture,
          builder: (context, found) => found.hasError
              ? missing
              : found.data == null
              ? const SizedBox(height: 48)
              // Decoded no larger than a screen, whatever size the file claims to be.
              : Image(
                  image: _image ??= BoundedImage(found.data!, width: 1600, height: 2400),
                  semanticLabel: block.alt.isEmpty ? null : block.alt,
                  errorBuilder: (_, _, _) => missing,
                ),
        ),
      );
    }
    final base = switch (block.heading) {
      0 => theme.textTheme.bodyLarge!,
      1 => theme.textTheme.headlineSmall!,
      2 => theme.textTheme.titleLarge!,
      _ => theme.textTheme.titleMedium!,
    };
    final text = Text.rich(
      TextSpan(
        children: [
          for (final run in block.runs)
            TextSpan(
              text: run.text,
              style: TextStyle(
                fontWeight: run.bold ? FontWeight.bold : null,
                fontStyle: run.italic ? FontStyle.italic : null,
                fontFamily: run.mono ? 'monospace' : null,
                color: run.link == null ? null : theme.colorScheme.primary,
                decoration: run.link == null ? null : TextDecoration.underline,
              ),
              recognizer: run.link == null
                  ? null
                  : (_taps..add(TapGestureRecognizer()..onTap = () => widget.onLink(run.link!))).last,
            ),
        ],
      ),
      style: base.copyWith(height: 1.5),
    );
    return Padding(
      padding: padding,
      child: block.marker == null
          ? text
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(width: 32, child: Text(block.marker!, style: base.copyWith(height: 1.5))),
                Expanded(child: text),
              ],
            ),
    );
  }
}

/// Which page to open: the saved one, kept within the book.
int _pageAt(String? location, int pages) =>
    (int.tryParse(location ?? '') ?? 1).clamp(1, pages < 1 ? 1 : pages);

/// A comic, a page at a time.
class _Pages extends StatefulWidget {
  const _Pages({
    super.key,
    required this.title,
    required this.pages,
    required this.location,
    required this.rightToLeft,
    required this.picture,
    required this.onMoved,
  });
  final String title;
  final int pages;
  final String? location;
  final bool rightToLeft;
  final Future<Uint8List> Function(int) picture;
  final _Moved onMoved;

  @override
  State<_Pages> createState() => _PagesState();
}

class _PagesState extends State<_Pages> {
  late int _page = _pageAt(widget.location, widget.pages);
  late final _controller = PageController(initialPage: _page - 1);
  final _loaded = <int, Future<Uint8List>>{};

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<Uint8List> _load(int page) {
    // Only the pages nearby are held, so that a long comic does not fill memory.
    _loaded.removeWhere((other, _) => (other - page).abs() > 2);
    return _loaded.putIfAbsent(page, () => widget.picture(page));
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(widget.title)),
    body: PageView.builder(
      controller: _controller,
      reverse: widget.rightToLeft,
      itemCount: widget.pages,
      onPageChanged: (index) {
        setState(() => _page = index + 1);
        widget.onMoved('$_page', _page / widget.pages);
      },
      itemBuilder: (context, index) => FutureBuilder(
        future: _load(index + 1),
        builder: (context, found) {
          if (found.hasError) {
            return Retry(
              message: 'This page could not be shown.',
              onRetry: () => setState(() => _loaded.remove(index + 1)),
            );
          }
          if (found.data == null) return const Center(child: CircularProgressIndicator());
          return InteractiveViewer(
            maxScale: 4,
            child: Center(
              child: Image(
                image: BoundedImage(found.data!, width: 2400, height: 3600),
                semanticLabel: 'Page ${index + 1}',
                errorBuilder: (_, _, _) => const Text('This page could not be shown.'),
              ),
            ),
          );
        },
      ),
    ),
    bottomNavigationBar: SafeArea(
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Text('Page $_page of ${widget.pages}', textAlign: TextAlign.center),
      ),
    ),
  );
}

/// A PDF, drawn a page at a time by the phone's own renderer.
class _Pdf extends StatefulWidget {
  const _Pdf({
    super.key,
    required this.title,
    required this.file,
    required this.location,
    required this.onMoved,
  });
  final String title;
  final Future<File> Function() file;
  final String? location;
  final _Moved onMoved;

  @override
  State<_Pdf> createState() => _PdfState();
}

class _PdfState extends State<_Pdf> {
  PdfController? _controller;
  int _page = 1;
  int _pages = 0;
  String? _error;

  @override
  void initState() {
    super.initState();
    _open();
  }

  Future<void> _open() async {
    setState(() => _error = null);
    try {
      final file = await widget.file();
      final document = await PdfDocument.openFile(file.path);
      if (!mounted) {
        await document.close();
        return;
      }
      setState(() {
        _pages = document.pagesCount;
        _page = _pageAt(widget.location, _pages);
        _controller = PdfController(document: Future.value(document), initialPage: _page);
      });
    } on ApiException catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Unreachable catch (error) {
      if (mounted) setState(() => _error = error.message);
    } on Object {
      // Whatever the phone's renderer makes of a damaged or locked file.
      if (mounted) setState(() => _error = 'This PDF could not be opened on this phone.');
    }
  }

  @override
  void dispose() {
    _controller?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(widget.title)),
    body: _error != null
        ? Retry(message: _error!, onRetry: _open)
        : _controller == null
        ? const Center(child: CircularProgressIndicator())
        : PdfView(
            controller: _controller!,
            onPageChanged: (page) {
              setState(() => _page = page);
              widget.onMoved('$page', _pages == 0 ? 0 : page / _pages);
            },
          ),
    bottomNavigationBar: _pages == 0
        ? null
        : SafeArea(
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Text('Page $_page of $_pages', textAlign: TextAlign.center),
            ),
          ),
  );
}
