/// Covers for the car. It runs as another app, which can't read this app's files and is
/// never given the account's token or the address of the audio proxy. So a cover that is
/// already on the phone is copied to one folder, and `CarArtProvider.kt` serves only that.
library;

import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';

/// The authority of `CarArtProvider` in the Android manifest.
const carArtAuthority = 'app.shelfphonic.mobile.art';

/// The name of the folder, under the app's files, on both sides.
const carArtFolder = 'car_art';

/// The address other apps can read [cover] at, or null if it could not be copied.
Uri? publishCarArt(Directory folder, File cover) {
  // The path holds the account's folder, the book and the cover's version, all random, so
  // the name can't be guessed by someone who was not told it.
  final name = '${sha256.convert(utf8.encode(cover.path)).toString().substring(0, 32)}.jpg';
  final target = File('${folder.path}/$name');
  try {
    if (!target.existsSync()) {
      folder.createSync(recursive: true);
      cover.copySync('${target.path}.new').renameSync(target.path);
    }
  } on FileSystemException {
    return null;
  }
  return Uri(scheme: 'content', host: carArtAuthority, path: name);
}
