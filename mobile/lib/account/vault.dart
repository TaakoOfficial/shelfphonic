import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// Where tokens are kept.
abstract class Vault {
  Future<String?> read(String key);
  Future<void> write(String key, String value);
  Future<void> delete(String key);
}

/// The Keychain on iOS, and storage encrypted with a key in the Keystore on Android.
class SecureVault implements Vault {
  // Readable while the screen is locked, so that playback can renew its token. Not copied
  // to another phone by a backup.
  final _storage = const FlutterSecureStorage(
    iOptions: IOSOptions(accessibility: KeychainAccessibility.first_unlock_this_device),
  );

  @override
  Future<String?> read(String key) => _storage.read(key: key);

  @override
  Future<void> write(String key, String value) => _storage.write(key: key, value: value);

  @override
  Future<void> delete(String key) => _storage.delete(key: key);
}
