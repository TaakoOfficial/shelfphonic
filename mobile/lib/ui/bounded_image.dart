/// A picture from a book, decoded no larger than a screen whatever size the file claims to be.
library;

import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart';

/// The most pixels a picture may claim. Scaling happens after decoding for most kinds of
/// file, so a small file claiming more would take all the phone's memory on the way.
const mostPixels = 50 * 1000 * 1000;

class BoundedImage extends ResizeImage {
  BoundedImage(Uint8List bytes, {required int width, required int height})
    : super(MemoryImage(bytes), width: width, height: height, policy: ResizeImagePolicy.fit);

  @override
  ImageStreamCompleter loadImage(ResizeImageKey key, ImageDecoderCallback decode) => super.loadImage(
    key,
    (ui.ImmutableBuffer buffer, {ui.TargetImageSizeCallback? getTargetSize}) => decode(
      buffer,
      // Called with the size the file claims, before anything is decoded.
      getTargetSize: (width, height) {
        if (width * height > mostPixels) throw StateError('The picture is too large to show.');
        return getTargetSize!(width, height);
      },
    ),
  );
}
