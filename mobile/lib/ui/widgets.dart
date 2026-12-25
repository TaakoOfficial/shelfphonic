import 'dart:io';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/models.dart';

/// 1:02:03, or 2:03 under an hour.
String clock(int ms) {
  final time = Duration(milliseconds: ms < 0 ? 0 : ms);
  final seconds = '${time.inSeconds % 60}'.padLeft(2, '0');
  if (time.inHours == 0) return '${time.inMinutes}:$seconds';
  return '${time.inHours}:${'${time.inMinutes % 60}'.padLeft(2, '0')}:$seconds';
}

String megabytes(int bytes) => '${(bytes / 1000000).toStringAsFixed(bytes < 10000000 ? 1 : 0)} MB';

class Cover extends StatefulWidget {
  const Cover({super.key, required this.account, required this.work});
  final Account account;
  final WorkSummary work;

  @override
  State<Cover> createState() => _CoverState();
}

class _CoverState extends State<Cover> {
  late Future<File?> _file = widget.account.covers.file(widget.work);

  @override
  void didUpdateWidget(Cover old) {
    super.didUpdateWidget(old);
    if (old.work.id != widget.work.id || old.work.coverVersion != widget.work.coverVersion) {
      _file = widget.account.covers.file(widget.work);
    }
  }

  @override
  Widget build(BuildContext context) => AspectRatio(
    aspectRatio: 1,
    child: ClipRRect(
      borderRadius: BorderRadius.circular(8),
      child: ColoredBox(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        child: FutureBuilder(
          future: _file,
          builder: (context, found) => found.data == null
              ? const Icon(Icons.menu_book, size: 32)
              : Image.file(
                  found.data!,
                  fit: BoxFit.contain,
                  errorBuilder: (_, _, _) => const Icon(Icons.menu_book, size: 32),
                ),
        ),
      ),
    ),
  );
}

/// A failure to load something, with a way to try again.
class Retry extends StatelessWidget {
  const Retry({super.key, required this.message, required this.onRetry});
  final String message;
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) => Center(
    heightFactor: 1,
    child: Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(message, textAlign: TextAlign.center),
          const SizedBox(height: 12),
          OutlinedButton(onPressed: onRetry, child: const Text('Try again')),
        ],
      ),
    ),
  );
}
