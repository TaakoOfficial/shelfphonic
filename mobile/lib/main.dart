import 'dart:async';
import 'dart:io';

import 'package:audio_service/audio_service.dart';
import 'package:audio_session/audio_session.dart';
import 'package:http/io_client.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'account/app_state.dart';
import 'account/vault.dart';
import 'player/audio_handler.dart';
import 'player/just_audio_engine.dart';
import 'player/media_proxy.dart';
import 'player/player_controller.dart';
import 'ui/app.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final session = await AudioSession.instance;
  await session.configure(const AudioSessionConfiguration.speech());
  final handler = await AudioService.init(
    builder: ShelfphonicAudioHandler.new,
    config: const AudioServiceConfig(
      androidNotificationChannelId: 'app.shelfphonic.playback',
      androidNotificationChannelName: 'Playback',
      androidNotificationOngoing: true,
      fastForwardInterval: skipForward,
      rewindInterval: skipBack,
    ),
  );
  final state = AppState(
    vault: SecureVault(),
    httpClient: IOClient(HttpClient()..connectionTimeout = const Duration(seconds: 15)),
    directory: await getApplicationSupportDirectory(),
    userAgent: 'Shelfphonic mobile (${Platform.operatingSystem})',
    engineFor: (api) async {
      final proxy = await MediaProxy.start(api);
      final engine = JustAudioEngine(proxy.urlFor, prepare: proxy.ensureRunning);
      return (
        engine: engine,
        close: () async {
          await engine.dispose();
          await proxy.close();
        },
      );
    },
    onAccount: handler.attach,
  );
  unawaited(state.restore());
  runApp(ShelfphonicApp(state: state));
}
