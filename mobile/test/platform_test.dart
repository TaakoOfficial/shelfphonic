/// Settings that only show their effect on a phone.
library;

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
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
}
