import 'dart:async';
import 'dart:io';

import 'package:audio_service/audio_service.dart';
import 'package:audio_session/audio_session.dart';
import 'package:http/io_client.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'account/app_state.dart';
import 'account/vault.dart';
import 'car/car_library.dart';
import 'player/audio_handler.dart';
import 'player/just_audio_engine.dart';
import 'player/media_proxy.dart';
import 'ui/app.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final session = await AudioSession.instance;
  await session.configure(const AudioSessionConfiguration.speech());
  // A car starts this with no screen open (docs/decisions/0047-mobile-app.md): nothing here
  // may wait for one. The state comes before the service, which may be asked at once.
  late final ShelfphonicAudioHandler handler;
  final state = AppState(
    vault: SecureVault(),
    httpClient: IOClient(HttpClient()..connectionTimeout = const Duration(seconds: 15)),
    directory: await getApplicationSupportDirectory(),
    userAgent: 'Shelfphonic mobile (${Platform.operatingSystem})',
    engineFor: (api) async {
      final proxy = await MediaProxy.start(api);
      final engine = JustAudioEngine(
        (source) =>
            proxy.urlFor(source.fileId, source.format, episode: source.episode, converted: source.converted),
        prepare: proxy.ensureRunning,
      );
      return (
        engine: engine,
        close: () async {
          await engine.dispose();
          await proxy.close();
        },
      );
    },
    onAccount: (player) => handler.attach(player),
  );
  handler = await AudioService.init(
    builder: () => ShelfphonicAudioHandler(CarLibrary(state)),
    config: audioConfig,
  );
  unawaited(state.restore());
  runApp(ShelfphonicApp(state: state));
}
