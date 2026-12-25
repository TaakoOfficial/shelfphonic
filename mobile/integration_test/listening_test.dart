/// Listening on an emulator or simulator against a real server: see listening_flow.dart. Run by
/// scripts/mobile_screenshots.py.
library;

import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shelfphonic/main.dart' as app;

import 'listening_flow.dart';
import 'support.dart';

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  // Draw as the app would by itself: the screenshots are of the screen.
  binding.framePolicy = LiveTestWidgetsFlutterBindingFramePolicy.fullyLive;

  testWidgets('listening', (tester) async {
    expect(environment.server, isNotEmpty, reason: 'run scripts/mobile_screenshots.py');
    WidgetsApp.debugAllowBannerOverride = false;
    addTearDown(() => WidgetsApp.debugAllowBannerOverride = true);
    final driver = Driver(tester, environment);
    await driver.signIn(app.main);
    await listening(driver);
  }, timeout: const Timeout(Duration(minutes: 20)));
}
