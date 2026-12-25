/// Which audio the phone's own player can't play, so that the server is asked to convert it.
/// See docs/decisions/0047-mobile-app.md.
library;

import 'package:flutter/foundation.dart';

import '../api/errors.dart';

/// Whether a file of this format has to be converted to be heard on this phone.
bool needsConversion(String format) => switch (format.toLowerCase()) {
  'wma' => true,
  // AVPlayer has no Ogg or WebM; Android's player has both.
  'ogg' || 'opus' || 'webm' => defaultTargetPlatform == TargetPlatform.iOS,
  _ => false,
};

/// Why converted audio could not be had, in words for the listener.
String conversionRefusal(Object error, String format) {
  final cannot = "This phone can't play ${format.toUpperCase()} audio";
  return switch (error) {
    ApiException(code: 'conversion_off') => '$cannot, and converting is turned off on the server.',
    ApiException(code: 'not_on_server') =>
      '$cannot. The server can convert it once it has its own copy of the episode.',
    // A server from before it could do this has no such address.
    ApiException(status: 404, code: 'not_found') => "$cannot, and this server can't convert it for the app.",
    ApiException(:final message) => '$cannot, and the server could not convert it: $message',
    _ => '$cannot by itself, so it needs a connection to the server.',
  };
}
