/// Settings that only show their effect on a phone.
library;

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:shelfphonic/car/car_art.dart';
import 'package:shelfphonic/player/audio_handler.dart';

void main() {
  test('the playback service stays in the foreground while paused', () {
    expect(audioConfig.androidStopForegroundOnPause, isFalse);
    expect(audioConfig.androidNotificationOngoing, isFalse);
  });

  test('Android is told to copy nothing to a backup or another phone', () {
    final manifest = File('android/app/src/main/AndroidManifest.xml').readAsStringSync();
    expect(manifest, contains('android:dataExtractionRules="@xml/data_extraction_rules"'));
    final rules = File('android/app/src/main/res/xml/data_extraction_rules.xml').readAsStringSync();
    for (final kind in ['cloud-backup', 'device-transfer']) {
      final section = rules.split('<$kind>').last.split('</$kind>').first;
      for (final domain in ['root', 'file', 'database', 'sharedpref', 'external', 'device_root']) {
        expect(section, contains('<exclude domain="$domain" path="." />'), reason: '$kind $domain');
      }
      expect(section, isNot(contains('<include')));
    }
  });

  test('Android Auto is offered the app, and only the covers are offered to other apps', () {
    const main = 'android/app/src/main';
    final manifest = File('$main/AndroidManifest.xml').readAsStringSync();
    expect(manifest, contains('android:name="com.google.android.gms.car.application"'));
    expect(manifest, contains('android:authorities="$carArtAuthority"'));
    expect(
      File('$main/res/xml/automotive_app_desc.xml').readAsStringSync(),
      contains('<uses name="media" />'),
    );
    final provider = File('$main/kotlin/app/shelfphonic/mobile/CarArtProvider.kt').readAsStringSync();
    expect(provider, contains('File(requireNotNull(context).filesDir, "$carArtFolder")'));
    // Found by name by the plugin, so a wrong one shows only on a phone.
    expect(File('$main/res/${audioConfig.androidNotificationIcon}.xml').existsSync(), isTrue);
  });
}
