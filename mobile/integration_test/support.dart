/// What the tests in this folder share: using the app as a person would, asking the server as
/// another device would, and asking scripts/mobile_screenshots.py for what the phone can't do
/// itself: photograph its screen, lose its connection and say what was asked of the server.
library;

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/account/app_state.dart';
import 'package:shelfphonic/ui/app.dart';

/// What scripts/mobile_screenshots.py passes to a test.
const environment = (
  server: String.fromEnvironment('SHELFPHONIC_URL'),
  direct: String.fromEnvironment('DIRECT_URL'),
  control: String.fromEnvironment('CAMERA_URL'),
  user: String.fromEnvironment('DEMO_USER'),
  password: String.fromEnvironment('DEMO_PASSWORD'),
);

typedef Environment = ({String server, String direct, String control, String user, String password});

class Driver {
  Driver(this.tester, this.env);
  final WidgetTester tester;
  final Environment env;

  Future<void> pass([Duration time = const Duration(milliseconds: 1500)]) async {
    final end = DateTime.now().add(time);
    while (DateTime.now().isBefore(end)) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  /// Spinners never settle, so this waits for what should appear instead.
  Future<void> until(bool Function() done, String what, {Duration patience = const Duration(seconds: 60)}) =>
      eventually(() async => done(), what, patience: patience);

  Future<void> eventually(
    Future<bool> Function() done,
    String what, {
    Duration patience = const Duration(seconds: 60),
  }) async {
    final end = DateTime.now().add(patience);
    while (!await done()) {
      if (DateTime.now().isAfter(end)) fail('Timed out waiting for $what');
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  Future<void> see(Finder finder) => until(() => finder.evaluate().isNotEmpty, '$finder');

  Future<void> tap(Finder finder) async {
    await see(finder);
    // A keyboard on its way up or down would move what is about to be tapped.
    FocusManager.instance.primaryFocus?.unfocus();
    await pass(const Duration(milliseconds: 500));
    await tester.ensureVisible(finder);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(finder);
    await pass(const Duration(milliseconds: 600));
  }

  Future<void> type(Finder field, String text) async {
    await tap(field);
    await tester.enterText(field, text);
    await pass(const Duration(milliseconds: 500));
  }

  Future<void> back() async {
    await tester.pageBack();
    await pass();
  }

  Finder tab(String label) => find.widgetWithText(NavigationDestination, label);

  Future<http.Response> _ask(String path) => http.post(Uri.parse('${env.control}/$path'));

  Future<void> shot(String name) async {
    FocusManager.instance.primaryFocus?.unfocus();
    await pass(const Duration(seconds: 2));
    expect((await _ask(name)).statusCode, 204, reason: 'screenshot $name');
  }

  /// Waits until a photograph of the screen shows this colour over at least a twentieth of
  /// it: the only way to tell that a page drawn as a picture is the right one.
  Future<void> shows(int colour, String name) => eventually(
    () async {
      final answer = await _ask('pixels/$name/${colour.toRadixString(16).padLeft(6, '0')}');
      expect(answer.statusCode, 200, reason: 'looking at the screen for $name');
      return double.parse(answer.body) > 0.05;
    },
    'the colour of $name on the screen',
    patience: const Duration(seconds: 30),
  );

  Future<void> offline() async => expect((await _ask('offline')).statusCode, 204);
  Future<void> online() async => expect((await _ask('online')).statusCode, 204);

  /// What the app has asked the server since [forget], as `GET /api/v1/...`.
  Future<List<String>> requests() async => (jsonDecode((await _ask('requests')).body) as List).cast<String>();
  Future<void> forget() async => expect((await _ask('forget')).statusCode, 204);

  double position() => tester.widget<Slider>(find.byType(Slider)).value;

  /// The phone's own player has to move the place on.
  Future<void> heard() async {
    await see(find.byTooltip('Pause'));
    await until(() => find.byType(LinearProgressIndicator).evaluate().isEmpty, 'the audio to load');
    final from = position();
    await until(() => position() > from + 2000, 'the audio to play from $from');
  }

  AppState get state => tester.widget<ShelfphonicApp>(find.byType(ShelfphonicApp)).state;
  Account get account => state.account!;

  /// Signs in, first signing out of whatever an earlier run left on the phone.
  Future<void> signIn(Future<void> Function() start) async {
    await start();
    await until(
      () =>
          find.byKey(const Key('address')).evaluate().isNotEmpty ||
          find.byType(NavigationBar).evaluate().isNotEmpty,
      'the app to start',
    );
    if (state.account != null) await state.signOut();
    await see(find.byKey(const Key('address')));
    await tester.enterText(find.byKey(const Key('address')), env.server);
    await tap(find.byKey(const Key('continue')));
    // The server is on this computer and has no https, which the app points out.
    await tap(find.text('Use it anyway'));
    await see(find.byKey(const Key('password')));
    await tester.enterText(find.byKey(const Key('username')), env.user);
    await tester.enterText(find.byKey(const Key('password')), env.password);
    await tap(find.byKey(const Key('continue')));
    await see(find.byType(NavigationBar));
    await pass();
  }

  Map<String, String>? _headers;

  /// Asked of the server itself, so it answers while the app has no connection.
  Future<Object?> api(String path, [Map<String, String>? query]) async {
    Uri at(String path, [Map<String, String>? query]) =>
        Uri.parse('${env.direct}/api/v1$path').replace(queryParameters: query);
    if (_headers == null) {
      final login = await http.post(
        at('/auth/login'),
        headers: {'content-type': 'application/json'},
        body: jsonEncode({'username': env.user, 'password': env.password}),
      );
      _headers = {'authorization': 'Bearer ${(jsonDecode(login.body) as Map)['access_token']}'};
    }
    final answer = await http.get(at(path, query), headers: _headers);
    expect(answer.statusCode, lessThan(300), reason: 'GET $path: ${answer.body}');
    return answer.body.isEmpty ? null : jsonDecode(answer.body);
  }

  /// The identifier of a book's one recording or ebook.
  Future<String> edition(String title) async {
    final works = await api('/works', {'q': title}) as Map;
    final found = (works['items'] as List).cast<Map<dynamic, dynamic>>().firstWhere(
      (w) => w['title'] == title,
    );
    final work = await api('/works/${found['id']}') as Map;
    return ((work['editions'] as List).first as Map)['id'] as String;
  }

  /// Back to the library with nothing playing, so that one part of a test failing says
  /// nothing about the next.
  Future<void> home() async {
    await online();
    tester.state<NavigatorState>(find.byType(Navigator).first).popUntil((route) => route.isFirst);
    account.continuation
      ..stay()
      ..dismissNote();
    account.queue.clear();
    await account.player.close();
    await pass();
    await tap(tab('Library'));
  }

  /// Opens a book's page, found the way a person finds one.
  Future<void> openBook(String title) async {
    await tap(tab('Library'));
    await type(find.byKey(const Key('search')), title);
    await pass();
    await tap(find.descendant(of: find.byType(SliverGrid), matching: find.text(title)).first);
    await until(
      () =>
          find.byKey(const Key('play')).evaluate().isNotEmpty ||
          find.byKey(const Key('read')).evaluate().isNotEmpty,
      'the page of $title',
    );
  }

  /// Runs each part by itself and fails at the end with all that went wrong.
  Future<void> parts(Map<String, Future<void> Function()> named) async {
    final failures = <String>[];
    for (final MapEntry(key: name, value: part) in named.entries) {
      try {
        await home();
        await part();
        final thrown = tester.takeException();
        if (thrown != null) throw thrown as Object;
      } on Object catch (error, trace) {
        failures.add('$name: $error\n$trace');
        debugPrint('FAILED $name: $error\n$trace');
        // What was on the screen when it went wrong.
        await _ask('failure-$name');
      }
    }
    expect(failures, isEmpty, reason: failures.join('\n\n'));
  }
}
