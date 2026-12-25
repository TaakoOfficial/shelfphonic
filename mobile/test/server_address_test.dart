import 'package:flutter_test/flutter_test.dart';
import 'package:shelfphonic/api/server_address.dart';

void main() {
  test('an address without a scheme is https, and a path is kept', () {
    final server = ServerAddress.parse(' books.example.com/shelf/ ');
    expect(server.toString(), 'https://books.example.com/shelf');
    expect(server.transport, Transport.secure);
    expect(
      server.api('/works', {'q': 'a b'}).toString(),
      'https://books.example.com/shelf/api/v1/works?q=a+b',
    );
  });

  test('plain http is refused except to a home network', () {
    for (final local in [
      'localhost:8080',
      '127.0.0.1',
      '10.1.2.3',
      '192.168.0.10:8484',
      '172.16.0.1',
      '172.31.255.1',
      '169.254.1.1',
      '[::1]',
      '[fe80::1]',
      '[fd12:3456::1]',
      'nas',
      'nas.local',
      'box.home.arpa',
    ]) {
      expect(ServerAddress.parse('http://$local').transport, Transport.localPlain, reason: local);
    }
    for (final public in [
      'books.example.com',
      '8.8.8.8',
      '172.32.0.1',
      '192.169.0.1',
      '100.100.0.1',
      '[2001:db8::1]',
      'localhost.example.com',
      '10.example.com',
      '134744072',
      'nas.local.example.com',
    ]) {
      expect(ServerAddress.parse('http://$public').transport, Transport.refused, reason: public);
    }
  });

  test('what is not a server address is refused', () {
    for (final bad in [
      '',
      'ftp://example.com',
      'https://',
      'https://a:b@example.com',
      'https://x.org/?q=1',
    ]) {
      expect(() => ServerAddress.parse(bad), throwsFormatException, reason: bad);
    }
  });
}
