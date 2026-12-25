/// What Android Auto can browse, search and start. See docs/decisions/0047-mobile-app.md.
///
/// Every app on the phone can ask the same: `audio_service` can't tell who is asking. So
/// nothing is listed until the person turns it on, and what is listed is only titles,
/// authors and covers. Identifiers that come back in may come from any app, and no text
/// here names the server.
library;

import 'dart:async';

import 'package:audio_service/audio_service.dart';

import '../account/app_state.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../downloads/downloads.dart';
import '../player/player_controller.dart';
import 'car_art.dart';

const rootId = AudioService.browsableRootId;
const recentId = AudioService.recentRootId;
const continueId = 'continue';
const downloadsId = 'downloads';
const librariesId = 'libraries';

/// How many books or ranges a car is given at once. It can't page, so a longer list is
/// split into ranges, and those into ranges again.
const carPageSize = 50;

const _continueCount = 20;
const _searchCount = 20;

/// How long a list waits for covers before it is shown without the rest.
const _artWait = Duration(seconds: 2);

/// How long anything here waits for the server.
const _serverWait = Duration(seconds: 8);

const _icons = 'android.resource://app.shelfphonic.mobile/drawable';

const _offline = "Can't reach your server. Downloaded books still play.";

/// Why something could not be listed or started, in words fit for the car.
class CarProblem implements Exception {
  CarProblem(this.message, {this.needsPhone = false});
  final String message;

  /// Something has to be done in the app first.
  final bool needsPhone;

  @override
  String toString() => message;
}

/// A book to start, and the account it is from.
class CarChoice {
  CarChoice(this.account, this.book);
  final Account account;
  final NowPlaying book;
}

/// One book of a list: a recording is named when it is the one kept on the phone.
typedef _Entry = ({WorkSummary work, String? editionId});

class CarLibrary {
  CarLibrary(this.state, {this.artWait = _artWait, this.serverWait = _serverWait});

  final AppState state;
  final Duration artWait;
  final Duration serverWait;

  Future<Account> _account() async {
    await state.restored;
    if (state.restoreError != null) {
      throw CarProblem('Open Shelfphonic on your phone', needsPhone: true);
    }
    final account = state.account;
    if (account == null) throw CarProblem('Sign in to Shelfphonic on your phone', needsPhone: true);
    if (!state.carAllowed) {
      throw CarProblem('Turn on Android Auto in Shelfphonic on your phone, under Account', needsPhone: true);
    }
    return account;
  }

  /// The items under [parentId]. An identifier that is not one of these has none. [onArt] is
  /// called if covers arrive after the list was given.
  Future<List<MediaItem>> children(String parentId, {void Function()? onArt}) async {
    try {
      final account = await _account();
      final parts = parentId.split(':');
      return switch (parts) {
        [rootId] => _tabs(),
        [recentId] => await _books(account, (await _continuing(account)).take(1).toList(), onArt),
        [continueId] => _orNote(
          await _books(account, await _continuing(account), onArt),
          'Nothing started yet',
        ),
        [downloadsId] => _orNote(await _downloads(account, onArt), 'Nothing downloaded yet'),
        [downloadsId, final start, final span] => await _downloads(account, onArt, _range(start, span)),
        [librariesId] => await _libraries(account, onArt),
        ['lib', final id] => _orNote(await _library(account, safeId(id), onArt), 'No audiobooks here'),
        ['lib', final id, final start, final span] => await _library(
          account,
          safeId(id),
          onArt,
          _range(start, span),
        ),
        _ => const [],
      };
    } on CarProblem catch (problem) {
      // The recent root is what the system offers to play on: a sentence is no use there.
      return parentId == recentId ? const [] : [_note(problem.message)];
    } on Unreachable {
      return [_note(_offline)];
    } on TimeoutException {
      return [_note(_offline)];
    } on FormatException {
      return const [];
    } on ApiException {
      return [_note('Your server could not answer. Try again.')];
    }
  }

  static MediaItem _note(String text) => MediaItem(id: 'note:$text', title: text, playable: false);

  static List<MediaItem> _orNote(List<MediaItem> items, String text) => items.isEmpty ? [_note(text)] : items;

  static MediaItem _folder(String id, String title, {String? subtitle, String? icon}) => MediaItem(
    id: id,
    title: title,
    artist: subtitle,
    playable: false,
    artUri: icon == null ? null : Uri.parse('$_icons/$icon'),
  );

  /// Three of them: a car shows at most four, and only folders.
  List<MediaItem> _tabs() => [
    _folder(continueId, 'Continue', icon: 'ic_car_continue'),
    _folder(downloadsId, 'Downloaded', icon: 'ic_car_downloads'),
    _folder(librariesId, 'Library', icon: 'ic_car_library'),
  ];

  Future<Object?> _get(Account account, String path, [Map<String, String>? query]) =>
      account.api.get(path, query).timeout(serverWait);

  Future<WorkPage> _works(Account account, Map<String, String> query) async => WorkPage.fromJson(
    await _get(account, '/works', {'kind': 'audiobook', 'available': 'true', ...query})
        as Map<String, dynamic>,
  );

  /// Books only: the car is not offered podcasts.
  List<Download> _kept(Account account) => [
    for (final download in account.downloads.all())
      if (download.complete && download.work != null && download.edition.playable) download,
  ]..sort((a, b) => a.title.toLowerCase().compareTo(b.title.toLowerCase()));

  static _Entry _entry(Download download) => (work: download.work!.summary, editionId: download.editionId);

  /// What the account is in the middle of: the server's list, or without a connection the
  /// books on the phone that were started, the latest first.
  Future<List<_Entry>> _continuing(Account account) async {
    try {
      final page = await _works(account, {
        'progress': 'started',
        'sort': 'listened',
        'order': 'desc',
        'page_size': '$_continueCount',
      });
      return [for (final work in page.items) (work: work, editionId: null)];
    } on Unreachable {
      return _startedHere(account);
    } on TimeoutException {
      return _startedHere(account);
    }
  }

  List<_Entry> _startedHere(Account account) {
    final started = <({Download download, int at})>[];
    for (final download in _kept(account)) {
      final place = account.progress.local(download.editionId);
      if (place != null && place.finished != true) started.add((download: download, at: place.heardAt));
    }
    started.sort((a, b) => b.at.compareTo(a.at));
    return [for (final item in started.take(_continueCount)) _entry(item.download)];
  }

  /// A range of a long list, as `start` and `span`.
  static ({int start, int span}) _range(String start, String span) {
    final from = int.parse(start);
    final length = int.parse(span);
    var allowed = carPageSize;
    while (allowed < length && allowed < 100000000) {
      allowed *= carPageSize;
    }
    if (from < 0 || length != allowed || from % carPageSize != 0) throw const FormatException();
    return (start: from, span: length);
  }

  /// The folders of one level of a list of [total] books.
  List<MediaItem> _ranges(String parentId, int total, ({int start, int span})? range) {
    var span = carPageSize;
    if (range == null) {
      while (total > span * carPageSize) {
        span *= carPageSize;
      }
    } else {
      span = range.span ~/ carPageSize;
    }
    final from = range?.start ?? 0;
    final to = range == null || from + range.span > total ? total : from + range.span;
    return [
      for (var start = from; start < to; start += span)
        _folder(
          '$parentId:$start:$span',
          '${start + 1} – ${start + span < total ? start + span : total}',
          subtitle: 'By title',
        ),
    ];
  }

  Future<List<MediaItem>> _downloads(
    Account account,
    void Function()? onArt, [
    ({int start, int span})? range,
  ]) async {
    final kept = _kept(account);
    final whole = range == null && kept.length <= carPageSize;
    if (whole || range?.span == carPageSize) {
      final entries = kept.skip(range?.start ?? 0).take(carPageSize).map(_entry).toList();
      return _books(account, entries, onArt);
    }
    return _ranges(downloadsId, kept.length, range);
  }

  Future<List<MediaItem>> _libraries(Account account, void Function()? onArt) async {
    final libraries = [
      for (final item in await _get(account, '/libraries') as List)
        Library.fromJson(item as Map<String, dynamic>),
    ];
    // One library is not worth choosing.
    if (libraries.length == 1) {
      return _orNote(await _library(account, libraries.first.id, onArt), 'No audiobooks here');
    }
    return _orNote([
      for (final library in libraries) _folder('lib:${library.id}', library.name),
    ], 'No libraries');
  }

  Future<List<MediaItem>> _library(
    Account account,
    String id,
    void Function()? onArt, [
    ({int start, int span})? range,
  ]) async {
    final leaf = range == null || range.span == carPageSize;
    final page = await _works(account, {
      'library': id,
      'sort': 'title',
      'order': 'asc',
      'page': '${leaf ? (range?.start ?? 0) ~/ carPageSize + 1 : 1}',
      'page_size': '${leaf ? carPageSize : 1}',
    });
    if (leaf && (range != null || page.total <= carPageSize)) {
      return _books(account, [for (final work in page.items) (work: work, editionId: null)], onArt);
    }
    return _ranges('lib:$id', page.total, range);
  }

  /// The items for [entries], with the covers that are on the phone or arrive in time. A few
  /// are fetched at once.
  Future<List<MediaItem>> _books(Account account, List<_Entry> entries, void Function()? onArt) async {
    final art = List<Uri?>.filled(entries.length, null);
    var next = 0;
    var given = false;
    var late = false;
    Future<void> fetch() async {
      while (next < entries.length) {
        final index = next++;
        try {
          final cover = await account.covers.file(entries[index].work);
          if (cover == null || state.account != account || !state.carAllowed) continue;
          art[index] = publishCarArt(state.carArt, cover);
          if (given && art[index] != null) late = true;
        } on Exception {
          // Shown without one.
        }
      }
    }

    final all = Future.wait([for (var i = 0; i < 6; i++) fetch()]);
    try {
      await all.timeout(artWait);
    } on TimeoutException {
      if (onArt != null) {
        unawaited(
          all.then((_) {
            if (late) onArt();
          }),
        );
      }
    }
    given = true;
    return [
      for (final (i, entry) in entries.indexed)
        MediaItem(
          id: entry.editionId == null ? 'book:${entry.work.id}' : 'book:${entry.work.id}:${entry.editionId}',
          title: entry.work.title,
          artist: entry.work.authors.join(', '),
          artUri: art[i],
          playable: true,
        ),
    ];
  }

  static String _plain(String text) => text.toLowerCase().trim().replaceAll(RegExp(r'\s+'), ' ');

  /// Books on the phone and on the server that match, a title that is what was asked first.
  Future<List<_Entry>> _find(Account account, String query) async {
    var asked = _plain(query);
    if (asked.length > 200) asked = asked.substring(0, 200);
    if (asked.isEmpty) return const [];
    final words = asked.split(' ');
    final found = <String, _Entry>{};
    for (final download in _kept(account)) {
      final work = download.work!.summary;
      final text = _plain('${work.title} ${work.authors.join(' ')} ${work.series.join(' ')}');
      if (words.every(text.contains)) found[work.id] = _entry(download);
    }
    try {
      final page = await _works(account, {'q': asked, 'page_size': '$_searchCount'});
      for (final work in page.items) {
        found.putIfAbsent(work.id, () => (work: work, editionId: null));
      }
    } on Unreachable {
      if (found.isEmpty) throw CarProblem(_offline);
    } on TimeoutException {
      if (found.isEmpty) throw CarProblem(_offline);
    }
    int rank(_Entry entry) {
      final title = _plain(entry.work.title);
      if (title == asked) return 0;
      if (title.startsWith(asked)) return 1;
      return title.contains(asked) ? 2 : 3;
    }

    final ranked = [for (final (i, entry) in found.values.indexed) (rank: rank(entry), i: i, entry: entry)]
      ..sort((a, b) => a.rank != b.rank ? a.rank - b.rank : a.i - b.i);
    return [for (final item in ranked.take(_searchCount)) item.entry];
  }

  /// What the car's search screen lists.
  Future<List<MediaItem>> search(String query, {void Function()? onArt}) async {
    try {
      final account = await _account();
      return await _books(account, await _find(account, query), onArt);
    } on CarProblem {
      return const [];
    } on ApiException {
      return const [];
    } on FormatException {
      return const [];
    }
  }

  /// The book a media id stands for.
  Future<CarChoice> choose(String mediaId) async {
    final account = await _account();
    final parts = mediaId.split(':');
    if (parts.length < 2 || parts.length > 3 || parts.first != 'book') throw CarProblem('That is not a book');
    try {
      return await _open(account, safeId(parts[1]), parts.length == 3 ? safeId(parts[2]) : null);
    } on FormatException {
      throw CarProblem('That is not a book');
    }
  }

  /// "Play …", as the assistant hears it. Nothing asked for means carry on.
  Future<CarChoice> chooseBySearch(String query, [Map<String, dynamic>? extras]) async {
    final account = await _account();
    String? extra(String name) => extras?['android.intent.extra.$name'] is String
        ? extras!['android.intent.extra.$name'] as String
        : null;
    final plain = _plain(query);
    final asked = <String>{
      for (final words in [
        extra('title'),
        query,
        plain.replaceFirst(RegExp(r'^(the )?(audio ?book|book) '), ''),
        plain.replaceFirst(RegExp(r' (audio ?book|book)$'), ''),
        extra('artist'),
      ])
        if (words != null && words.trim().isNotEmpty) _plain(words),
    };
    if (asked.isEmpty) return resume();
    try {
      for (final words in asked) {
        final found = await _find(account, words);
        if (found.isNotEmpty) return await _open(account, found.first.work.id, found.first.editionId);
      }
    } on ApiException {
      throw CarProblem('Your server could not answer. Try again.');
    } on FormatException {
      throw CarProblem('Your server could not answer. Try again.');
    }
    throw CarProblem('No audiobook found for that');
  }

  /// The book to carry on with, when nothing in particular was asked for.
  Future<CarChoice> resume() async {
    final account = await _account();
    try {
      var entries = await _continuing(account);
      if (entries.isEmpty) entries = [for (final download in _kept(account).take(1)) _entry(download)];
      if (entries.isEmpty) throw CarProblem('Choose a book to play');
      return await _open(account, entries.first.work.id, entries.first.editionId);
    } on ApiException {
      throw CarProblem('Your server could not answer. Try again.');
    } on FormatException {
      throw CarProblem('Your server could not answer. Try again.');
    }
  }

  Future<CarChoice> _open(Account account, String workId, String? editionId) async {
    final kept = _kept(account)
        .where((d) => d.work!.id == workId && (editionId == null || d.editionId == editionId))
        .firstOrNull;
    WorkDetail? work;
    var wanted = editionId;
    // A named recording that is all on the phone needs nothing from the server.
    if (editionId != null && kept != null) work = kept.work!;
    if (work == null) {
      try {
        work = WorkDetail.fromJson(await _get(account, '/works/$workId') as Map<String, dynamic>);
      } on Exception catch (error) {
        if (error is ApiException && error.status == 404) throw CarProblem('That book is no longer there');
        if (error is! Unreachable && error is! TimeoutException) {
          throw CarProblem('Your server could not answer. Try again.');
        }
        if (kept == null) throw CarProblem(_offline);
        work = kept.work!;
        wanted = kept.editionId;
      }
    }
    final playable = work.playable;
    final edition =
        playable.where((e) => e.id == wanted).firstOrNull ??
        playable.where((e) => e.id == work!.summary.progressEditionId).firstOrNull ??
        playable.firstOrNull;
    if (edition == null) throw CarProblem('That book has no audio to play');
    final cover = await account.covers.file(work.summary).timeout(artWait, onTimeout: () => null);
    return CarChoice(account, NowPlaying(work, edition, cover: cover));
  }
}
