/// Podcasts, bookmarks, playlists, the play queue, continuous listening, converted audio and
/// the Account settings, with the real player. The books are short tones made by
/// scripts/mobile_screenshots.py, which also serves the podcast's feed.
library;

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/car/car_library.dart';
import 'package:shelfphonic/ui/lists.dart';
import 'package:shelfphonic/ui/player_screen.dart';

import 'support.dart';

const podcast = 'The Tidewatch Hour';
const episode = 'Lamps and Ledgers';

/// Ten minutes with chapters.
const long = 'The Slow Ledger';

/// Two short books each for a playlist, for the queue and for a series.
const listed = ['Heron Watch', 'Plover Watch'];
const queued = ['Gannet Hour', 'Kittiwake Hour'];
const series = ['The First Beacon', 'The Second Beacon'];

/// Ogg/Opus, which AVPlayer can't play.
const opus = 'The Tin Whistle';

Future<void> listening(Driver d) async {
  final tester = d.tester;
  final android = defaultTargetPlatform == TargetPlatform.android;

  Future<int> heardTo(String edition) async =>
      (await d.api('/editions/$edition/progress') as Map?)?['position_ms'] as int? ?? 0;

  Future<void> play(String title) async {
    await d.openBook(title);
    await d.tap(find.byKey(const Key('play')));
    await d.see(find.byType(Slider));
  }

  /// Waits for something else to start by itself and be heard.
  Future<void> follows(String title) async {
    await d.until(
      () => d.account.player.current?.title == title,
      '$title to start by itself',
      patience: const Duration(seconds: 90),
    );
    await d.see(find.descendant(of: find.byType(PlayerScreen), matching: find.text(title)));
    await d.heard();
  }

  Future<void> podcasts() async {
    await d.tap(d.tab('Podcasts'));
    await d.tap(find.widgetWithText(ListTile, podcast));
    await d.tap(find.widgetWithText(ListTile, episode));
    await d.see(find.textContaining('Notes on the lamps'));
    await d.shot('15-episode');
    final id = ((await d.api('/podcasts') as List).single as Map)['id'] as String;
    final found =
        ((await d.api('/podcasts/$id', {'page': '0'}) as Map)['episodes'] as List)
                .cast<Map<dynamic, dynamic>>()
                .firstWhere((e) => e['title'] == episode)['id']
            as String;
    Future<int> reached() async =>
        (await d.api('/episodes/$found/progress') as Map?)?['position_ms'] as int? ?? 0;

    await d.forget();
    await d.tap(find.byKey(const Key('play')));
    await d.see(find.byType(Slider));
    await d.heard();
    expect(await d.requests(), contains('GET /api/v1/episodes/$found/stream'));
    await d.shot('16-podcast-player');
    await d.tap(find.byKey(const Key('toggle')));
    // Far enough in that starting again from the beginning would show.
    await d.tap(find.byTooltip('Forward 30 seconds'));
    final paused = d.position();
    expect(paused, greaterThan(30000));
    await d.eventually(
      () async => ((await reached()) - paused).abs() < 3000,
      'the server to have the place $paused in the episode',
    );
    await d.back();

    await d.tap(find.byKey(const Key('download')));
    await d.see(find.text('Remove download'));
    // Put away, so that what plays next is opened afresh from the phone.
    await d.account.player.close();
    await d.offline();
    await d.back();
    await d.back();
    await d.tap(d.tab('Downloads'));
    await d.tap(find.widgetWithText(ListTile, episode));
    await d.see(find.byType(Slider));
    expect(d.position(), closeTo(paused, 8000), reason: 'it carries on where it was');
    await d.heard();
    expect(find.textContaining("couldn't be played"), findsNothing);
  }

  Future<void> bookmarks() async {
    final edition = await d.edition(long);
    Future<List<Map<dynamic, dynamic>>> marks() async =>
        (await d.api('/editions/$edition/bookmarks') as List).cast<Map<dynamic, dynamic>>();
    Future<void> sheet() => d.tap(find.widgetWithText(ActionChip, 'Bookmarks'));
    Future<void> close() async {
      await tester.tapAt(const Offset(40, 80));
      await d.pass();
    }

    await play(long);
    await d.heard();
    await d.tap(find.byKey(const Key('toggle')));
    await d.see(find.byTooltip('Play'));
    final marked = d.position().round();
    await sheet();
    await d.see(find.text('No bookmarks in this book yet.'));
    await d.type(find.byKey(const Key('bookmark-name')), 'Where the ledger opens');
    await d.tap(find.byKey(const Key('bookmark-add')));
    await d.see(find.widgetWithText(ListTile, 'Where the ledger opens'));
    await d.shot('17-bookmarks');
    final kept = (await marks()).single;
    expect(kept['title'], 'Where the ledger opens');
    expect(kept['seconds'], marked ~/ 1000);
    await close();

    for (var i = 0; i < 3; i++) {
      await d.tap(find.byTooltip('Forward 30 seconds'));
    }
    expect(d.position(), closeTo(marked + 90000, 2000));
    await sheet();
    await d.tap(find.widgetWithText(ListTile, 'Where the ledger opens'));
    expect(d.position(), closeTo(marked, 1000), reason: 'the bookmark is gone to');
    await d.tap(find.byKey(const Key('toggle')));
    await d.heard();
    await d.tap(find.byKey(const Key('toggle')));

    await sheet();
    await d.tap(find.byTooltip('Delete bookmark'));
    await d.see(find.text('No bookmarks in this book yet.'));
    expect(await marks(), isEmpty);
    await close();
  }

  Future<void> playlists() async {
    final editions = [for (final title in listed) await d.edition(title)];
    Future<List<String>> held() async => [
      for (final list in await d.api('/lists') as List)
        ...((list as Map)['edition_ids'] as List? ?? const []).cast<String>(),
    ];

    await d.openBook(listed[0]);
    await d.tap(find.byKey(const Key('list-add')));
    await d.tap(find.text('New playlist…'));
    await d.type(find.byKey(const Key('list-name')), 'Night watch');
    await d.tap(find.widgetWithText(TextButton, 'Save'));
    await d.see(find.text('Added to Night watch.'));
    await d.back();
    await d.openBook(listed[1]);
    await d.tap(find.byKey(const Key('list-add')));
    await d.tap(find.widgetWithText(SimpleDialogOption, 'Night watch'));
    await d.eventually(() async => listEquals(await held(), editions), 'both books on the list');
    await d.back();

    await d.tap(d.tab('Lists'));
    await d.tap(find.widgetWithText(ListTile, 'Night watch'));
    await d.see(find.widgetWithText(ListTile, listed[1]));
    await d.tap(find.byTooltip('More').first);
    await d.tap(find.text('Move down'));
    await d.eventually(
      () async => listEquals(await held(), editions.reversed.toList()),
      'the server to have the new order',
    );
    await d.shot('18-playlist');

    await d.tap(find.byKey(const Key('play-list')));
    await d.see(find.byType(Slider));
    expect(d.account.player.current!.title, listed[1]);
    await d.heard();
    await follows(listed[0]);
    await d.eventually(
      () async => await heardTo(editions[1]) > 18000,
      'the server to have the first one heard to its end',
    );
  }

  Future<void> queue() async {
    final editions = [for (final title in queued) await d.edition(title)];
    for (final title in queued) {
      await d.openBook(title);
      await d.tap(find.byKey(const Key('queue-add')));
      await d.see(find.text('Added to the queue.'));
      await d.back();
    }
    await d.tap(d.tab('Lists'));
    await d.see(find.text('2 to play next, on this phone'));
    await d.tap(find.widgetWithText(ListTile, 'Play queue'));
    Finder row(String title) => find.descendant(of: find.byType(QueueScreen), matching: find.text(title));
    await d.see(row(queued[0]));
    await d.tap(find.byTooltip('More').last);
    await d.tap(find.text('Move up'));
    expect(d.account.queue.items.map((i) => i.title), queued.reversed);
    await d.shot('19-queue');

    await d.tap(row(queued[1]));
    await d.see(find.byType(Slider));
    await d.heard();
    expect(d.account.queue.items.map((i) => i.title), [queued[0]]);
    await follows(queued[0]);
    expect(d.account.queue.items, isEmpty);
    await d.eventually(
      () async => await heardTo(editions[1]) > 18000,
      'the server to have the first one heard to its end',
    );
  }

  /// The Account switches, and what the one for series does when a book ends.
  Future<void> settings() async {
    bool on(String key) => tester.widget<SwitchListTile>(find.byKey(Key(key))).value;
    Future<void> flip(String key, bool to) async {
      await d.tap(d.tab('Account'));
      await d.see(find.byKey(Key(key)));
      expect(on(key), !to, reason: 'the $key switch before');
      await d.tap(find.byKey(Key(key)));
      expect(on(key), to, reason: 'the $key switch after');
    }

    await flip('rewind', false);
    expect(d.state.stepBack, isFalse);
    await flip('rewind', true);
    expect(d.state.stepBack, isTrue);

    await flip('series', false);
    await play(series[0]);
    await d.heard();
    await d.until(
      () => !d.account.player.playing && d.position() > 19000,
      'the first book to end',
      patience: const Duration(seconds: 90),
    );
    await d.pass(const Duration(seconds: 5));
    expect(find.textContaining('Next in Signal Fires'), findsNothing);
    expect(d.account.player.current!.title, series[0]);
    await d.back();
    await d.back();

    await flip('series', true);
    await play(series[0]);
    await d.heard();
    await d.see(find.textContaining('Next in Signal Fires, number 2: ${series[1]}'));
    await d.shot('20-next-in-series');
    await follows(series[1]);
  }

  /// What Android Auto is given: the app's own library for cars, asked as it asks.
  Future<void> car() async {
    await d.tap(d.tab('Account'));
    await d.see(find.byKey(const Key('rewind')));
    if (!android) {
      expect(find.byKey(const Key('car')), findsNothing);
      return;
    }
    Future<List<String>> offered() async => [
      for (final item in await CarLibrary(d.state).children(continueId)) item.title,
    ];
    // Something to be in it.
    await play(long);
    await d.heard();
    await d.tap(find.byKey(const Key('toggle')));
    await d.back();
    await d.back();
    await d.tap(d.tab('Account'));

    const refused = ['Turn on Android Auto in Shelfphonic on your phone, under Account'];
    expect(await offered(), refused);
    await d.tap(find.byKey(const Key('car')));
    expect(tester.widget<SwitchListTile>(find.byKey(const Key('car'))).value, isTrue);
    await d.eventually(() async => (await offered()).contains(long), 'the car to be given the books');
    await d.shot('21-android-auto');
    await d.tap(find.byKey(const Key('car')));
    expect(await offered(), refused);
  }

  /// Ogg/Opus plays as it is on Android, and converted by the server on an iPhone.
  Future<void> converted() async {
    await d.openBook(opus);
    if (android) {
      await d.see(find.byKey(const Key('download')));
    } else {
      await d.see(find.textContaining("this phone can't play OPUS files"));
      expect(find.byKey(const Key('download')), findsNothing);
    }
    await d.forget();
    await d.tap(find.byKey(const Key('play')));
    await d.see(find.byType(Slider));
    await d.heard();
    final asked = await d.requests();
    final direct = asked.where((r) => RegExp(r'^GET /api/v1/files/[^/]+/stream').hasMatch(r));
    final segments = asked.where((r) => RegExp(r'/hls/(seg|end)-\d+\.ts').hasMatch(r));
    if (android) {
      expect(direct, isNotEmpty, reason: '$asked');
      expect(asked.where((r) => r.contains('/hls/')), isEmpty);
    } else {
      expect(segments, isNotEmpty, reason: '$asked');
      expect(direct, isEmpty, reason: 'the phone was not sent what it cannot play');
    }
    expect(find.textContaining("couldn't be played"), findsNothing);
    await d.shot('22-opus');
  }

  await d.parts({
    'podcast': podcasts,
    'bookmarks': bookmarks,
    'playlist': playlists,
    'queue': queue,
    'settings': settings,
    'android-auto': car,
    'opus': converted,
  });
}
