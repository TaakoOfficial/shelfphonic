# Shelfphonic mobile

The Android and iOS app, one Flutter codebase. It talks to a server's native API. What it does
and what has not been tried is in the [user guide](../docs/user-guide.md#mobile-app); the
decisions behind it are in [ADR 0047](../docs/decisions/0047-mobile-app.md).

Use the Flutter version named in [the workflow](../.github/workflows/mobile.yml).

```sh
flutter pub get
dart format --output=none --set-exit-if-changed .
flutter analyze
flutter test
flutter run                     # on a connected phone or emulator
```

Android Auto can be tried without a car with Google's
[Desktop Head Unit](https://developer.android.com/training/cars/testing/dhu); turn it on in the app
under **Account** first. That has not been done yet.

`test/live_test.dart` runs against a real server, and is skipped unless one is named. It makes
accounts and a library, so give it a throwaway server with no accounts yet, on this computer,
and a folder of audio that server may read:

```sh
python ../scripts/mobile_live_test.py
```

`integration_test/screenshots_test.dart` uses the app on an emulator or simulator, against a
server with invented demo books, and takes screenshots into `build/screenshots`. The
[Screenshots workflow](../.github/workflows/screenshots.yml) does this for both. It needs the
server built, ffmpeg and Pillow:

```sh
python ../scripts/mobile_screenshots.py android   # or ios, on a Mac
```
