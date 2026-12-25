/// Where a server is, and whether it is safe to send a password there.
library;

enum Transport {
  /// HTTPS.
  secure,

  /// HTTP to an address on a home network. Allowed only after the person agrees.
  localPlain,

  /// HTTP to anything else. Never used.
  refused,
}

class ServerAddress {
  ServerAddress._(this.base);

  /// The address as typed, without a trailing slash. A path is kept, for servers behind a
  /// proxy that serves them under one.
  final Uri base;

  /// Reads what a person typed. Without a scheme it is taken to be HTTPS. Throws
  /// [FormatException] with a sentence to show.
  factory ServerAddress.parse(String input) {
    var text = input.trim();
    if (text.isEmpty) throw const FormatException('Type the address of your server.');
    if (!text.contains('://')) text = 'https://$text';
    final uri = Uri.tryParse(text);
    if (uri == null || uri.host.isEmpty || !(uri.isScheme('https') || uri.isScheme('http'))) {
      throw const FormatException('That is not a web address, such as https://books.example.com.');
    }
    if (uri.userInfo.isNotEmpty || uri.hasQuery || uri.hasFragment) {
      throw const FormatException('Leave out user names, passwords and anything after ? or #.');
    }
    var path = uri.path;
    while (path.endsWith('/')) {
      path = path.substring(0, path.length - 1);
    }
    return ServerAddress._(uri.replace(path: path));
  }

  Transport get transport {
    if (base.isScheme('https')) return Transport.secure;
    return isLocalHost(base.host) ? Transport.localPlain : Transport.refused;
  }

  /// A route of the native API, such as `/works`.
  Uri api(String path, [Map<String, String>? query]) => base.replace(
    path: '${base.path}/api/v1$path',
    queryParameters: query == null || query.isEmpty ? null : query,
  );

  @override
  String toString() => base.toString();
}

/// Whether a host is on this device or a home network: a private or link-local IP address,
/// a name under `.local` or `.home.arpa`, or a name without a dot.
bool isLocalHost(String host) {
  final name = host.toLowerCase();
  if (name == 'localhost' || name.endsWith('.localhost')) return true;
  if (name.contains(':')) {
    // IPv6: loopback, link-local (fe80::/10) and unique local (fc00::/7).
    return name == '::1' || RegExp(r'^(fe[89ab]|f[cd])[0-9a-f]{0,2}:').hasMatch(name);
  }
  final parts = name.split('.');
  final numbers = parts.map(int.tryParse).toList();
  if (parts.length == 4 && numbers.every((n) => n != null && n >= 0 && n <= 255)) {
    final [a, b, _, _] = numbers.cast<int>();
    return a == 127 ||
        a == 10 ||
        (a == 192 && b == 168) ||
        (a == 172 && b >= 16 && b <= 31) ||
        (a == 169 && b == 254);
  }
  // A bare number is an IPv4 address written another way, and may be a public one.
  if (parts.length == 1) return int.tryParse(name) == null;
  return name.endsWith('.local') || name.endsWith('.home.arpa');
}
