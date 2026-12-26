/** How the dashboard words what the server measured. Nothing missing is filled in. */
import { bytes, device } from '#lib/format.ts';
import type { ActivePlayback } from '#lib/api/client.ts';

export const UNMEASURED = 'Not measured';

export function size(value: number | null | undefined): string {
	return value == null ? UNMEASURED : bytes(value);
}

export function rate(value: number | null | undefined): string {
	return value == null ? UNMEASURED : `${bytes(value)}/s`;
}

export function percent(value: number | null | undefined): string {
	return value == null ? UNMEASURED : `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;
}

export function latency(ms: number | null | undefined): string {
	if (ms == null) return UNMEASURED;
	return ms < 1 ? 'under 1 ms' : `${Math.round(ms).toLocaleString()} ms`;
}

export function uptime(seconds: number): string {
	const days = Math.floor(seconds / 86_400);
	const hours = Math.floor((seconds % 86_400) / 3600);
	const minutes = Math.floor((seconds % 3600) / 60);
	if (days > 0) return `${days} d ${hours} hr`;
	if (hours > 0) return `${hours} hr ${minutes} min`;
	return minutes > 0 ? `${minutes} min` : 'under a minute';
}

/** `part` of `whole`, or nothing when there is no whole to speak of. */
export function share(part: number, whole: number): number | null {
	return whole > 0 ? (part / whole) * 100 : null;
}

const kbps = (bits: number) => `${Math.round(bits / 1000)} kbit/s`;

const SOURCES: Record<string, string> = {
	local: 'Local folder',
	s3: 'S3 bucket',
	webdav: 'WebDAV server',
	plugin: 'Storage plugin',
	download: 'Episode kept on the server',
	feed: "Passed on from the podcast's server"
};

export function sourceName(kind: string, library?: string | null): string {
	const name = SOURCES[kind] ?? kind;
	return library ? `${name}, ${library}` : name;
}

/** What a playback is, as pairs of name and value. */
export function playbackDetails(playback: ActivePlayback): [string, string][] {
	const unsent = 'Nothing sent yet';
	const converted =
		playback.converted == null
			? unsent
			: playback.converted
				? `Converted to MP3${playback.converted_bitrate ? `, ${kbps(playback.converted_bitrate)}` : ''}`
				: 'Direct';
	return [
		['Client', playback.client ? device(playback.client) : 'Unknown'],
		['Device', playback.device ?? 'Not given by the client'],
		['Format', playback.format?.toUpperCase() ?? unsent],
		['Delivery', converted],
		[
			'Source',
			playback.source ? sourceName(playback.source.kind, playback.source.library) : unsent
		],
		['File bitrate', playback.file_bitrate ? kbps(playback.file_bitrate) : 'Unknown'],
		['Sent', bytes(playback.sent_bytes)],
		['Sending now', rate(playback.bytes_per_second)]
	];
}
