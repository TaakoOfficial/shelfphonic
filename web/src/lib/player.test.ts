import { describe, expect, it, vi } from 'vitest';

vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} });
vi.stubGlobal('Audio', class extends EventTarget {});
vi.stubGlobal(
	'document',
	Object.assign(new EventTarget(), { createElement: () => new EventTarget() })
);
vi.stubGlobal('addEventListener', () => {});
const { indexAt, playlistLength, tracksOf } = await import('./player.svelte.ts');

const file = (id: string, duration_ms: number | null) => ({
	id,
	name: `${id}.mp3`,
	format: 'mp3',
	size: 1,
	needs_conversion: false,
	duration_ms
});

describe('tracks', () => {
	it('places files one after another and leaves out unreadable ones', () => {
		const tracks = tracksOf([file('a', 1000), file('broken', null), file('b', 500)]);
		expect(tracks.map((t) => [t.id, t.start])).toEqual([
			['a', 0],
			['b', 1000]
		]);
	});

	it('adds up the segments of a playlist', () => {
		const text =
			'#EXTM3U\n#EXT-X-TARGETDURATION:11\n#EXTINF:10.000,\nseg-0.ts\n#EXTINF:4.250,\nend-1.ts\n';
		expect(playlistLength(text)).toBe(14_250);
		expect(playlistLength('#EXTM3U\n')).toBe(0);
	});

	it('finds what is playing at a position', () => {
		const starts = [0, 1000, 1500];
		expect([-5, 0, 999, 1000, 1499, 99_999].map((p) => indexAt(starts, p))).toEqual([
			0, 0, 0, 1, 1, 2
		]);
		expect(indexAt([], 5)).toBe(0);
	});
});
