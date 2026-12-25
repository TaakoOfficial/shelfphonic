/// What follows a book in its series, as the web player decides it.
library;

import '../api/client.dart';
import '../api/errors.dart';
import '../api/models.dart';
import '../downloads/downloads.dart';

/// The first and last number a place in a series covers: "2.5", or "1-3" for three in one.
(double, double)? numbersOf(String? sequence) {
  final found = RegExp(r'^\s*(\d+(?:\.\d+)?)(?:\s*-\s*(\d+(?:\.\d+)?))?').firstMatch(sequence ?? '');
  if (found == null) return null;
  final first = double.parse(found[1]!);
  final last = double.parse(found[2] ?? found[1]!);
  return (first, last < first ? first : last);
}

/// The books that come after a place in a series, nearest first. Books without a number have
/// no known place. With [adjacent], only the very next number will do, for when not every
/// book of the series is known.
List<(WorkSummary, String)> following(
  List<WorkSummary> books,
  String series, {
  required String after,
  required String? sequence,
  bool adjacent = false,
}) {
  final current = numbersOf(sequence);
  if (current == null) return [];
  final last = current.$2;
  final found = <(double, WorkSummary, String)>[];
  for (final book in books) {
    final place = book.seriesPlaces.where((s) => s.id == series).firstOrNull?.sequence;
    final numbers = numbersOf(place);
    if (book.id == after || numbers == null) continue;
    final first = numbers.$1;
    if (first <= last || (adjacent && first > last + 1)) continue;
    found.add((first, book, place!));
  }
  found.sort((a, b) => a.$1.compareTo(b.$1));
  return [for (final (_, book, place) in found) (book, place)];
}

/// The next book of a series, announced before it starts.
class UpNext {
  UpNext({
    required this.workId,
    required this.editionId,
    required this.title,
    required this.series,
    required this.sequence,
  });
  final String workId;
  final String editionId;
  final String title;
  final String series;
  final String sequence;
}

Future<List<WorkSummary>> _inSeries(ApiClient api, String series) async {
  final books = <WorkSummary>[];
  for (var page = 1; ; page++) {
    final found = WorkPage.fromJson(
      await api.get('/works', {
        'series': series,
        'kind': 'audiobook',
        'available': 'true',
        'sort': 'sequence',
        'page': '$page',
        'page_size': '200',
      }) as Map<String, dynamic>,
    );
    books.addAll(found.items);
    if (found.items.isEmpty || books.length >= found.total) return books;
  }
}

/// The next book that can be listened to, preferring the same narrators. Without a
/// connection only what is kept on the phone counts, and only the very next number, so that
/// no book is passed over unnoticed.
Future<UpNext?> nextInSeries(
  ApiClient api,
  Downloads downloads,
  WorkDetail work,
  List<String> narrators,
) async {
  for (final series in work.summary.seriesPlaces) {
    var offline = false;
    List<WorkSummary> books;
    try {
      books = await _inSeries(api, series.id);
    } on Unreachable {
      offline = true;
      books = [
        for (final download in downloads.all())
          if (download.complete && download.work != null) download.work!.summary,
      ];
    }
    final after = following(books, series.id, after: work.id, sequence: series.sequence, adjacent: offline);
    for (final (book, sequence) in after) {
      WorkDetail? found;
      final kept = [
        for (final download in downloads.all())
          if (download.complete && download.work?.id == book.id) download,
      ];
      if (offline) {
        found = kept.firstOrNull?.work;
      } else {
        found = WorkDetail.fromJson(await api.get('/works/${book.id}') as Map<String, dynamic>);
      }
      final playable = [
        for (final edition in found?.playable ?? const <Edition>[])
          if (!offline || kept.any((d) => d.editionId == edition.id)) edition,
      ];
      final edition =
          playable.where((e) => e.id == found?.summary.progressEditionId).firstOrNull ??
          playable.where((e) => e.narrators.any(narrators.contains)).firstOrNull ??
          playable.firstOrNull;
      if (edition != null) {
        return UpNext(
          workId: book.id,
          editionId: edition.id,
          title: found!.summary.title,
          series: series.name,
          sequence: sequence,
        );
      }
      // Kept copies are few: one that can't be played must not let a later one jump in.
      if (offline) break;
    }
  }
  return null;
}
