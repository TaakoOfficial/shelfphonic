/// Reading an EPUB, a PDF and a comic: from the server, from the copy on the phone, and without
/// a connection with the place kept. The books are made by scripts/mobile_screenshots.py, which
/// gives each page of the PDF and the comic a colour of its own.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pdfx/pdfx.dart';

import 'support.dart';

const epub = 'The Salt Almanac';
const pdf = 'Harbour Signals';
const comic = 'Gull and Crate';

const pdfColours = [0xe00000, 0x00b000, 0x0000e0];
const comicColours = [0xe600e6, 0xf0dc00, 0x00d2e6];
const chartColour = 0xff7800;

/// [drawsPdf] is false where there is no renderer for one, as on a computer.
Future<void> reading(Driver d, {bool drawsPdf = true}) async {
  final tester = d.tester;

  Future<Map<dynamic, dynamic>?> place(String edition) async =>
      await d.api('/editions/$edition/reading') as Map?;
  Future<void> serverAt(String edition, String location) => d.eventually(
    () async => RegExp('^(?:$location)\$').hasMatch((await place(edition))?['location'] as String? ?? ''),
    'the server to have the place $location',
    patience: const Duration(seconds: 20),
  );

  /// The number of the paragraph at the top of the page, by the rule the reader itself uses.
  int topParagraph(int chapter) {
    final view = tester.getRect(find.byType(CustomScrollView).last);
    final shown = <int>[];
    for (var n = 1; n <= 40; n++) {
      final found = find.textContaining('Tide note $chapter.$n:');
      if (found.evaluate().isEmpty) continue;
      final box = tester.getRect(found);
      if (box.bottom > view.top + 8 && box.top < view.bottom) shown.add(n);
    }
    expect(shown, isNotEmpty, reason: 'chapter $chapter shows none of its paragraphs');
    return shown.first;
  }

  Finder chart() => find.byWidgetPredicate((w) => w is Image && w.semanticLabel == 'Chart of the shoals');

  Future<void> scroll() async {
    await tester.drag(find.byType(CustomScrollView).last, const Offset(0, -500));
    await d.pass();
  }

  Future<void> turn(Finder pages) async {
    await tester.fling(pages, const Offset(-300, 0), 1200);
    await d.pass();
  }

  Future<void> keep(String title) async {
    await d.tap(find.byKey(const Key('download-ebook')));
    await d.see(find.text('Remove download'));
    await d.back();
    await d.tap(d.tab('Downloads'));
    await d.see(find.widgetWithText(ListTile, title));
  }

  Future<void> open(String title) => d.tap(find.widgetWithText(ListTile, title));

  Future<void> readEpub() async {
    final edition = await d.edition(epub);
    await d.openBook(epub);
    await d.tap(find.byKey(const Key('read')));
    await d.see(find.textContaining('Tide note 1.1:'));
    // Its picture, fetched from the server and drawn.
    await d.see(chart());
    await d.shows(chartColour, '10-epub-picture');

    await d.tap(find.byTooltip('Next chapter'));
    await d.see(find.textContaining('Tide note 2.1:'));
    await scroll();
    await scroll();
    final top = topParagraph(2);
    expect(top, greaterThan(1), reason: 'the page did not scroll');
    await serverAt(edition, r'1:[1-9]\d*');
    final read = (await place(edition))!['location'] as String;
    expect(find.text('0%'), findsNothing);
    await d.shot('11-epub');
    await d.back();

    await d.tap(find.byKey(const Key('read')));
    await d.see(find.textContaining('Tide note 2.$top:'));
    expect(topParagraph(2), top, reason: 'it opens where it was left');
    await d.back();

    await keep(epub);
    await d.offline();
    await open(epub);
    await d.see(find.textContaining('Tide note 2.$top:'));
    expect(topParagraph(2), top, reason: 'the kept copy opens at the same place');
    await scroll();
    final further = topParagraph(2);
    expect(further, greaterThan(top));
    // Longer than the reader waits before writing a place down.
    await d.pass(const Duration(seconds: 4));
    await d.shot('12-epub-offline');
    await d.back();
    expect((await place(edition))!['location'], read, reason: 'nothing can have reached the server');
    // Still without a connection, the new place is the phone's.
    await open(epub);
    await d.see(find.textContaining('Tide note 2.$further:'));
    expect(topParagraph(2), further);
    await d.back();
    // And the picture was kept with the book.
    await open(epub);
    await d.tap(find.byTooltip('Previous chapter'));
    await d.see(chart());
    await d.shows(chartColour, '12-epub-offline-picture');
    await d.tap(find.byTooltip('Next chapter'));
    await d.back();

    await d.online();
    await open(epub);
    await d.see(find.textContaining('Tide note 2.'));
    await d.eventually(
      () async => (await place(edition))!['location'] != read,
      'the place read offline to reach the server',
      patience: const Duration(seconds: 20),
    );
    expect(find.text('Read elsewhere'), findsNothing);
  }

  /// A PDF or a comic of four pages. The last is never reached: a finished book starts again.
  Future<void> readPages(
    String title,
    Finder pages,
    List<int> colours,
    String name, {
    bool drawn = true,
  }) async {
    final edition = await d.edition(title);
    Future<void> at(int page, String picture) async {
      await d.see(find.text('Page $page of 4'));
      if (drawn) await d.shows(colours[page - 1], picture);
    }

    await d.openBook(title);
    await d.tap(find.byKey(const Key('read')));
    await at(1, '$name-1');
    await turn(pages);
    await at(2, name);
    await serverAt(edition, '2');
    await d.back();
    await d.tap(find.byKey(const Key('read')));
    await at(2, '$name-again');
    await d.back();

    await keep(title);
    await d.offline();
    await open(title);
    await at(2, '$name-offline');
    await turn(pages);
    await at(3, '$name-offline-3');
    await d.pass(const Duration(seconds: 4));
    await d.back();
    expect((await place(edition))!['location'], '2', reason: 'nothing can have reached the server');
    await open(title);
    await at(3, '$name-offline-kept');
    await d.back();

    await d.online();
    await open(title);
    await at(3, '$name-online');
    await serverAt(edition, '3');
    expect(find.text('Read elsewhere'), findsNothing);
  }

  await d.parts({
    'epub': readEpub,
    'pdf': () => readPages(pdf, find.byType(PdfView), pdfColours, '13-pdf', drawn: drawsPdf),
    'comic': () => readPages(comic, find.byType(PageView), comicColours, '14-comic'),
  });
}
