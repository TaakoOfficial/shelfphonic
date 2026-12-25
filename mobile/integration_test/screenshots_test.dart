/// The real app on a phone against a real server, used the way a person would, with a
/// screenshot at each stop. Run by scripts/mobile_screenshots.py, which makes the server and
/// its demo books, and takes the screenshots.
library;

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/main.dart' as app;

const server = String.fromEnvironment('SHELFPHONIC_URL');
const camera = String.fromEnvironment('CAMERA_URL');
const user = String.fromEnvironment('DEMO_USER');
const password = String.fromEnvironment('DEMO_PASSWORD');

const streamed = 'The Lantern Coast';
const kept = 'Night Ferry to Aulis';

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  // Draw as the app would by itself: the screenshots are of the screen.
  binding.framePolicy = LiveTestWidgetsFlutterBindingFramePolicy.fullyLive;

  testWidgets('sign in, browse, listen, download and sign out', (tester) async {
    expect(server, isNotEmpty, reason: 'run scripts/mobile_screenshots.py');
    WidgetsApp.debugAllowBannerOverride = false;
    addTearDown(() => WidgetsApp.debugAllowBannerOverride = true);

    Future<void> pass([Duration time = const Duration(milliseconds: 1500)]) async {
      final end = DateTime.now().add(time);
      while (DateTime.now().isBefore(end)) {
        await tester.pump(const Duration(milliseconds: 100));
      }
    }

    /// Spinners never settle, so this waits for what should appear instead.
    Future<void> until(bool Function() done, String what) async {
      final end = DateTime.now().add(const Duration(seconds: 60));
      while (!done()) {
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

    Future<void> covers(int atLeast) => until(
      () =>
          find.byType(Image).evaluate().length >= atLeast && find.byIcon(Icons.menu_book).evaluate().isEmpty,
      'at least $atLeast covers',
    );

    Future<void> shot(String name) async {
      FocusManager.instance.primaryFocus?.unfocus();
      await pass(const Duration(seconds: 2));
      final answer = await http.post(Uri.parse('$camera/$name'));
      expect(answer.statusCode, 204, reason: 'screenshot $name');
    }

    double position() => tester.widget<Slider>(find.byType(Slider)).value;

    /// The phone's own player has to move the place on.
    Future<void> heard() async {
      await see(find.byTooltip('Pause'));
      await until(() => find.byType(LinearProgressIndicator).evaluate().isEmpty, 'the book to load');
      final from = position();
      await until(() => position() > from + 2000, 'the audio to play from $from');
    }

    Finder tile(String title) => find.text(title).first;
    Finder tab(String label) => find.widgetWithText(NavigationDestination, label);

    Future<void> run() async {
      await app.main();
      await see(find.byKey(const Key('address')));
      await shot('01-add-server');

      await tester.enterText(find.byKey(const Key('address')), server);
      await tap(find.byKey(const Key('continue')));
      // The server is on this computer and has no https, which the app points out.
      await tap(find.text('Use it anyway'));
      await see(find.byKey(const Key('password')));
      await tester.enterText(find.byKey(const Key('username')), user);
      await tester.enterText(find.byKey(const Key('password')), password);
      await tap(find.byKey(const Key('continue')));

      await see(find.text('Continue listening'));
      await covers(5);
      await shot('02-library');

      await tester.enterText(find.byKey(const Key('search')), 'Mara');
      await until(
        () =>
            find.text('Orchard Hours').evaluate().isEmpty &&
            find.text('The Drowned Bell').evaluate().isNotEmpty,
        'the search results',
      );
      await covers(3);
      await shot('03-search');
      // The screenshot took the focus away, and typing goes nowhere without it.
      await tap(find.byKey(const Key('search')));
      await tester.enterText(find.byKey(const Key('search')), '');
      await see(find.text('Continue listening'));
      await covers(5);

      await tap(tile(streamed));
      await see(find.byKey(const Key('download')));
      await see(find.textContaining('lighthouse'));
      await covers(1);
      await shot('04-book');

      await tap(find.byKey(const Key('play')));
      await see(find.byType(Slider));
      await heard();
      expect(position(), greaterThan(60 * 60 * 1000), reason: 'it carries on where the listener was');
      await shot('05-player');

      await tap(find.text('Chapters'));
      await see(find.text('Low Water'));
      await shot('06-chapters');
      await tester.tapAt(const Offset(40, 120));
      await pass();

      await tap(find.byKey(const Key('toggle')));
      await see(find.byTooltip('Play'));
      final reached = position();
      await pass(const Duration(seconds: 3));
      expect(await savedPosition(streamed), closeTo(reached, 5000), reason: 'the server has the place');

      await tester.pageBack();
      await pass();
      await tap(find.byKey(const Key('download')));
      await see(find.text('Remove download'));
      await tester.pageBack();
      await pass();
      await covers(4);
      await shot('07-library-with-player');

      await tap(tile(kept));
      await tap(find.byKey(const Key('download')));
      await see(find.text('Remove download'));
      await tester.pageBack();
      await pass();

      await tap(tab('Downloads'));
      await see(find.widgetWithText(ListTile, kept));
      expect(find.byTooltip('Remove download'), findsNWidgets(2));
      await covers(2);
      await shot('08-downloads');

      // This one plays from the copy on the phone.
      await tap(find.widgetWithText(ListTile, kept));
      await see(find.byType(Slider));
      await heard();
      await tap(find.byKey(const Key('toggle')));
      await tester.pageBack();
      await pass();

      await tap(tab('Account'));
      await see(find.text(user));
      await shot('09-account');
      await tap(find.byKey(const Key('sign-out')));
      await tap(find.widgetWithText(TextButton, 'Sign out'));
      await see(find.byKey(const Key('address')));
    }

    try {
      await run();
    } on Object {
      // What was on the screen when it went wrong.
      await http.post(Uri.parse('$camera/failure'));
      rethrow;
    }
  }, timeout: const Timeout(Duration(minutes: 10)));
}

/// Where the server says the listener is, asked as another device would.
Future<int> savedPosition(String title) async {
  Uri api(String path, [Map<String, String>? query]) =>
      Uri.parse('$server/api/v1$path').replace(queryParameters: query);
  final login = await http.post(
    api('/auth/login'),
    headers: {'content-type': 'application/json'},
    body: jsonEncode({'username': user, 'password': password}),
  );
  final headers = {'authorization': 'Bearer ${(jsonDecode(login.body) as Map)['access_token']}'};
  Future<Map<String, dynamic>> get(Uri uri) async =>
      jsonDecode((await http.get(uri, headers: headers)).body) as Map<String, dynamic>;
  final works = await get(api('/works', {'q': title}));
  final work = await get(api('/works/${((works['items'] as List).first as Map)['id']}'));
  final edition = ((work['editions'] as List).first as Map)['id'];
  return (await get(api('/editions/$edition/progress')))['position_ms'] as int;
}
