import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import 'home.dart';
import 'sign_in.dart';
import 'widgets.dart';

class ShelfphonicApp extends StatefulWidget {
  const ShelfphonicApp({super.key, required this.state});
  final AppState state;

  @override
  State<ShelfphonicApp> createState() => _ShelfphonicAppState();
}

class _ShelfphonicAppState extends State<ShelfphonicApp> with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  // Coming back to the app is when a connection is most likely to have returned.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) unawaited(widget.state.sync());
  }

  ThemeData _theme(Brightness brightness) => ThemeData(
    colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xFF6D4AFF), brightness: brightness),
  );

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final account = widget.state.account;
      return MaterialApp(
        // A new account, or none, starts with no screens of the last one.
        key: ObjectKey(account),
        title: 'Shelfphonic',
        theme: _theme(Brightness.light),
        darkTheme: _theme(Brightness.dark),
        home: widget.state.restoring
            ? const Scaffold(body: Center(child: CircularProgressIndicator()))
            : widget.state.restoreError != null
            ? Scaffold(
                body: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Retry(
                      message: widget.state.restoreError!,
                      onRetry: () => unawaited(widget.state.restore()),
                    ),
                    TextButton(onPressed: widget.state.abandonRestore, child: const Text('Sign in again')),
                  ],
                ),
              )
            : account == null
            ? SignInScreen(state: widget.state)
            : HomeScreen(state: widget.state, account: account),
      );
    },
  );
}
