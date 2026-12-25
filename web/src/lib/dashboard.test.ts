import { describe, expect, it } from 'vitest';
import type { ActivePlayback } from '#lib/api/client.ts';
import { latency, percent, playbackDetails, rate, share, size, uptime } from './dashboard.ts';

const playback: ActivePlayback = {
	account: 'lee',
	paused: false,
	sent_bytes: 0,
	started_at: 0
};

describe('dashboard words', () => {
	it('says when something was not measured rather than showing zero', () => {
		for (const worded of [size(null), rate(undefined), percent(null), latency(null)]) {
			expect(worded).toBe('Not measured');
		}
		expect(rate(0)).toBe('0 bytes/s');
		expect(percent(0)).toBe('0.0%');
		expect(share(1, 0)).toBeNull();
		expect(share(1, 4)).toBe(25);
	});

	it('words times', () => {
		expect(uptime(30)).toBe('under a minute');
		expect(uptime(3720)).toBe('1 hr 2 min');
		expect(uptime(90_000)).toBe('1 d 1 hr');
		expect(latency(0.2)).toBe('under 1 ms');
	});

	it('does not guess what a playback is before anything was sent', () => {
		const details = Object.fromEntries(playbackDetails(playback));
		expect(details.Format).toBe('Nothing sent yet');
		expect(details.Delivery).toBe('Nothing sent yet');
		expect(details['File bitrate']).toBe('Unknown');
		expect(details['Sending now']).toBe('Not measured');
	});

	it('words a converted playback', () => {
		const details = Object.fromEntries(
			playbackDetails({
				...playback,
				converted: true,
				converted_bitrate: 96_000,
				format: 'm4b',
				source: { kind: 's3', library: 'Books' }
			})
		);
		expect(details.Delivery).toBe('Converted to MP3, 96 kbit/s');
		expect(details.Format).toBe('M4B');
		expect(details.Source).toBe('S3 bucket, Books');
	});
});
