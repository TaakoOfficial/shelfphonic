import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shelfphonic/api/client.dart';
import 'package:shelfphonic/api/models.dart';
import 'package:shelfphonic/api/server_address.dart';
import 'package:shelfphonic/downloads/downloads.dart';

import 'support.dart';

void main() {
  late Directory folder;
  final work = WorkDetail.fromJson(workJson(files: 1));

  setUp(() => folder = temporary());
  tearDown(() => folder.deleteSync(recursive: true));

  Downloads downloads(http.StreamedResponse Function() file) => Downloads(
    directory: folder,
    api: ApiClient(
      server: ServerAddress.parse('https://books.example.com'),
      httpClient: MockClient.streaming((request, _) async {
        if (!request.url.path.endsWith('/auth/refresh')) return file();
        return http.StreamedResponse(Stream.value(utf8.encode(jsonEncode(grant(1)))), 200);
      }),
      refreshToken: 'refresh-0',
      userAgent: 'test',
      saveRefreshToken: (_) async {},
      onSessionEnded: () {},
    ),
  );

  test('closing stops a download that is waiting on a silent server', () async {
    final body = StreamController<List<int>>();
    final kept = downloads(() => http.StreamedResponse(body.stream, 200, contentLength: 10));
    final fetching = kept.download(work, 'e1');
    body.add([1, 2, 3]);
    await pumpEventQueue(times: 100);
    await kept.close().timeout(const Duration(seconds: 2));
    expect(kept.isRunning('e1'), isFalse);
    await fetching.timeout(const Duration(seconds: 2));
    expect(body.hasListener, isFalse);
    await kept.download(work, 'e1');
    expect(kept.isRunning('e1'), isFalse, reason: 'nothing starts after closing');
  });

  test('a list that cannot be written does not leave the book stuck', () async {
    // A folder where the list belongs.
    Directory('${folder.path}/downloads.json/in-the-way').createSync(recursive: true);
    final kept = downloads(() => http.StreamedResponse(const Stream.empty(), 200));
    await kept.download(work, 'e1');
    expect(kept.isRunning('e1'), isFalse);
    expect(kept.errors['e1'], isNotNull);
  });

  test('a kept file is given the ending its player needs, and is still found', () async {
    final kept = downloads(
      () => http.StreamedResponse(Stream.value(List.filled(10, 1)), 200, contentLength: 10),
    );
    await kept.download(work, 'e1');
    final file = kept.audioFor('e1', 'f1', 'MP3')!;
    expect(file.path, endsWith('f1.mp3'));
    expect(file.existsSync(), isTrue);
    expect(kept.audioFor('e1', 'f1', 'mp3')!.path, endsWith('f1.mp3'));
    expect(kept.fileFor('e1', 'f1')!.path, endsWith('f1.mp3'));
    expect((kept.find('e1')!.complete, kept.find('e1')!.received), (true, 10));
    await kept.download(work, 'e1');
    expect(Directory('${folder.path}/books/e1').listSync(), hasLength(1), reason: 'not fetched again');
  });

  test('a refusal that breaks off is reported, not thrown', () async {
    for (final status in [403, 416]) {
      final kept = downloads(
        () => http.StreamedResponse(Stream.error(http.ClientException('reset')), status),
      );
      // A part to carry on from, so that 416 is looked at.
      Directory('${folder.path}/books/e1').createSync(recursive: true);
      File('${folder.path}/books/e1/f1.part').writeAsBytesSync([1]);
      File('${folder.path}/books/e1/f1.etag').writeAsStringSync('"a"');
      await kept.download(work, 'e1');
      expect(kept.errors['e1'], contains('connection was lost'), reason: '$status');
    }
  });
}
