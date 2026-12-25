/// The real app on a phone against a real server, used the way a person would, with a
/// screenshot at each stop. Run by scripts/mobile_screenshots.py, which makes the server and
/// its demo books, and takes the screenshots.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/main.dart' as app;

import 'support.dart';

const streamed = 'The Lantern Coast';
const kept = 'Night Ferry to Aulis';

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  // Draw as the app would by itself: the screenshots are of the screen.
  binding.framePolicy = LiveTestWidgetsFlutterBindingFramePolicy.fullyLive;

  testWidgets('sign in, browse, listen, download and sign out', (tester) async {
    expect(environment.server, isNotEmpty, reason: 'run scripts/mobile_screenshots.py');
    WidgetsApp.debugAllowBannerOverride = false;
    addTearDown(() => WidgetsApp.debugAllowBannerOverride = true);

    final d = Driver(tester, environment);
    final (pass, until, see, tap, shot, heard, position, tab) = (
      d.pass,
      d.until,
      d.see,
      d.tap,
      d.shot,
      d.heard,
      d.position,
      d.tab,
    );

    Future<void> covers(int atLeast) => until(
      () =>
          find.byType(Image).evaluate().length >= atLeast && find.byIcon(Icons.menu_book).evaluate().isEmpty,
      'at least $atLeast covers',
    );

    Finder tile(String title) => find.text(title).first;

    Future<void> run() async {
      await app.main();
      await see(find.byKey(const Key('address')));
      await shot('01-add-server');

      await tester.enterText(find.byKey(const Key('address')), environment.server);
      await tap(find.byKey(const Key('continue')));
      // The server is on this computer and has no https, which the app points out.
      await tap(find.text('Use it anyway'));
      await see(find.byKey(const Key('password')));
      await tester.enterText(find.byKey(const Key('username')), environment.user);
      await tester.enterText(find.byKey(const Key('password')), environment.password);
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
      expect(await savedPosition(d, streamed), closeTo(reached, 5000), reason: 'the server has the place');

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
      await see(find.text(environment.user));
      await shot('09-account');
      await tap(find.byKey(const Key('sign-out')));
      await tap(find.widgetWithText(TextButton, 'Sign out'));
      await see(find.byKey(const Key('address')));
    }

    try {
      await run();
    } on Object {
      // What was on the screen when it went wrong.
      await http.post(Uri.parse('${environment.control}/failure'));
      rethrow;
    }
  }, timeout: const Timeout(Duration(minutes: 10)));
}

/// Where the server says the listener is, asked as another device would.
Future<int> savedPosition(Driver d, String title) async {
  final edition = await d.edition(title);
  return (await d.api('/editions/$edition/progress') as Map)['position_ms'] as int;
}
