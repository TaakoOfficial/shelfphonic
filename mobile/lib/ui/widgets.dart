import 'dart:io';

import 'package:material_ui/material_ui.dart';

import '../account/app_state.dart';
import '../api/models.dart';
import '../player/formats.dart';

/// 1:02:03, or 2:03 under an hour.
String clock(int ms) {
  final time = Duration(milliseconds: ms < 0 ? 0 : ms);
  final seconds = '${time.inSeconds % 60}'.padLeft(2, '0');
  if (time.inHours == 0) return '${time.inMinutes}:$seconds';
  return '${time.inHours}:${'${time.inMinutes % 60}'.padLeft(2, '0')}:$seconds';
}

String megabytes(int bytes) => '${(bytes / 1000000).toStringAsFixed(bytes < 10000000 ? 1 : 0)} MB';

/// The cover of a book, or else of a podcast.
class Cover extends StatefulWidget {
  const Cover({super.key, required this.account, this.work, this.podcast});
  final Account account;
  final WorkSummary? work;
  final ({String id, String? version})? podcast;

  Future<File?> _load() =>
      work != null ? account.covers.file(work!) : account.covers.podcast(podcast!.id, podcast!.version);

  @override
  State<Cover> createState() => _CoverState();
}

class _CoverState extends State<Cover> {
  late Future<File?> _file = widget._load();

  @override
  void didUpdateWidget(Cover old) {
    super.didUpdateWidget(old);
    if (old.work?.id != widget.work?.id ||
        old.work?.coverVersion != widget.work?.coverVersion ||
        old.podcast != widget.podcast) {
      _file = widget._load();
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

/// Keeping one recording or episode on the phone: start, pause, resume and remove.
class DownloadControls extends StatelessWidget {
  const DownloadControls({
    super.key,
    required this.account,
    required this.id,
    required this.size,
    required this.onDownload,
    this.formats = const [],
    this.what = '',
  });

  /// Said on the button where there is more than one thing to download.
  final String what;

  /// Of the files, so that nothing is offered that this phone could not play.
  final Iterable<String> formats;
  final Account account;

  /// The edition or episode.
  final String id;

  /// In bytes, if it is known.
  final int? size;
  final VoidCallback onDownload;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: account.downloads,
    builder: (context, _) {
      final downloads = account.downloads;
      final kept = downloads.find(id);
      if (kept == null && !account.me.canDownload) return const SizedBox.shrink();
      final unplayable = formats.where(needsConversion).firstOrNull;
      if (kept == null && unplayable != null) {
        return Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text(
            "This can't be downloaded here: this phone can't play ${unplayable.toUpperCase()} files. "
            'It plays while connected, if the server can convert it.',
            textAlign: TextAlign.center,
          ),
        );
      }
      final error = downloads.errors[id];
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const SizedBox(height: 8),
          if (downloads.isRunning(id)) ...[
            LinearProgressIndicator(
              value: kept == null || (size ?? 0) == 0 ? null : (kept.received / size!).clamp(0, 1).toDouble(),
            ),
            TextButton(onPressed: () => downloads.cancel(id), child: const Text('Pause download')),
          ] else if (kept != null && kept.complete)
            OutlinedButton.icon(
              onPressed: () => downloads.remove(id),
              icon: const Icon(Icons.delete_outline),
              label: const Text('Remove download'),
            )
          else ...[
            OutlinedButton.icon(
              key: Key('download${what.isEmpty ? '' : '-$what'}'),
              onPressed: onDownload,
              icon: const Icon(Icons.download),
              label: Text(
                kept != null
                    ? 'Resume download'
                    : [
                        'Download',
                        if (what.isNotEmpty) what,
                        if (size != null) '(${megabytes(size!)})',
                      ].join(' '),
              ),
            ),
            if (kept != null)
              TextButton(onPressed: () => downloads.remove(id), child: const Text('Remove download')),
          ],
          if (error != null) Text(error, style: TextStyle(color: Theme.of(context).colorScheme.error)),
        ],
      );
    },
  );
}
