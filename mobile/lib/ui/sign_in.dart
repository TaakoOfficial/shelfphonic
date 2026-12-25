import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/client.dart';
import '../api/errors.dart';
import '../api/server_address.dart';

/// Adding a server and signing in to it: the address first, then the account.
class SignInScreen extends StatefulWidget {
  const SignInScreen({super.key, required this.state});
  final AppState state;

  @override
  State<SignInScreen> createState() => _SignInScreenState();
}

class _SignInScreenState extends State<SignInScreen> {
  final _address = TextEditingController();
  final _username = TextEditingController();
  final _password = TextEditingController();
  final _code = TextEditingController();

  /// Set once the server has been found, and accepted if it is not https.
  ServerAddress? _server;
  bool _needsCode = false;
  bool _busy = false;
  String? _error;

  @override
  void dispose() {
    for (final field in [_address, _username, _password, _code]) {
      field.dispose();
    }
    super.dispose();
  }

  Future<void> _attempt(Future<void> Function() work) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await work();
    } on FormatException catch (error) {
      _error = error.message;
    } on ApiException catch (error) {
      if (error.code == 'code_required') {
        _needsCode = true;
      } else {
        _error = error.message;
      }
    } on Unreachable catch (error) {
      _error = error.message;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<bool> _acceptPlain(ServerAddress server) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('This connection is not private'),
          content: Text(
            '$server does not use https. Anyone on the same network can read your password, your '
            'sign-in and what you listen to, or change what the app receives. Before sending your '
            'sign-in the app checks that your server is answering, but that does not stop someone who '
            'watched you sign in, or who passes traffic on to your server. Only continue on a '
            'network you trust, and use https if you can.',
          ),
          actions: [
            TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
            TextButton(onPressed: () => Navigator.pop(context, true), child: const Text('Use it anyway')),
          ],
        ),
      ) ??
      false;

  Future<void> _find() => _attempt(() async {
    final server = ServerAddress.parse(_address.text);
    if (server.transport == Transport.refused) {
      throw const FormatException(
        'That address does not use https. Over the internet your password would be sent in the '
        'open, so the app does not connect. Use an https address.',
      );
    }
    if (server.transport == Transport.localPlain && !await _acceptPlain(server)) return;
    await probeServer(widget.state.httpClient, server);
    _server = server;
  });

  Future<void> _signIn() => _attempt(
    () => widget.state.signInTo(
      _server!,
      username: _username.text.trim(),
      password: _password.text,
      code: _needsCode ? _code.text : null,
    ),
  );

  @override
  Widget build(BuildContext context) {
    final server = _server;
    final theme = Theme.of(context);
    return Scaffold(
      appBar: AppBar(title: const Text('Shelfphonic')),
      body: SafeArea(
        child: AutofillGroup(
          child: ListView(
            padding: const EdgeInsets.all(24),
            children: [
              if (widget.state.notice != null)
                Padding(padding: const EdgeInsets.only(bottom: 16), child: Text(widget.state.notice!)),
              if (server == null) ...[
                Text('Add your server', style: theme.textTheme.titleLarge),
                const SizedBox(height: 16),
                TextField(
                  key: const Key('address'),
                  controller: _address,
                  keyboardType: TextInputType.url,
                  autocorrect: false,
                  decoration: const InputDecoration(
                    labelText: 'Server address',
                    hintText: 'books.example.com',
                  ),
                  onSubmitted: (_) => _find(),
                ),
              ] else ...[
                Text('Sign in to ${server.base.host}', style: theme.textTheme.titleLarge),
                if (server.transport == Transport.localPlain)
                  Text('Not private: no https.', style: TextStyle(color: theme.colorScheme.error)),
                const SizedBox(height: 16),
                TextField(
                  key: const Key('username'),
                  controller: _username,
                  autocorrect: false,
                  autofillHints: const [AutofillHints.username],
                  textInputAction: TextInputAction.next,
                  decoration: const InputDecoration(labelText: 'Username'),
                ),
                TextField(
                  key: const Key('password'),
                  controller: _password,
                  obscureText: true,
                  autofillHints: const [AutofillHints.password],
                  decoration: const InputDecoration(labelText: 'Password'),
                  onSubmitted: (_) => _signIn(),
                ),
                if (_needsCode)
                  TextField(
                    key: const Key('code'),
                    controller: _code,
                    autofocus: true,
                    autocorrect: false,
                    autofillHints: const [AutofillHints.oneTimeCode],
                    decoration: const InputDecoration(
                      labelText: 'Code',
                      helperText: 'From your authenticator app, or a recovery code.',
                    ),
                    onSubmitted: (_) => _signIn(),
                  ),
              ],
              if (_error != null)
                Padding(
                  padding: const EdgeInsets.only(top: 16),
                  child: Text(_error!, style: TextStyle(color: theme.colorScheme.error)),
                ),
              const SizedBox(height: 24),
              FilledButton(
                key: const Key('continue'),
                onPressed: _busy ? null : (server == null ? _find : _signIn),
                child: Text(server == null ? 'Continue' : 'Sign in'),
              ),
              if (server != null)
                TextButton(
                  onPressed: _busy
                      ? null
                      : () => setState(() {
                          _server = null;
                          _needsCode = false;
                          _error = null;
                          _password.clear();
                        }),
                  child: const Text('Use another server'),
                ),
            ],
          ),
        ),
      ),
    );
  }
}
