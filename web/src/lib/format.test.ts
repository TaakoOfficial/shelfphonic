import { expect, test } from 'vitest';
import { bytes, clothColour, count, device, duration, splitNames, timestamp } from './format.ts';

test('durations and positions', () => {
	expect(duration(20_000)).toBe('under a minute');
	expect(duration(59.6 * 60_000)).toBe('1 hr');
	expect(duration(125 * 60_000)).toBe('2 hr 5 min');
	expect(timestamp(3_723_900)).toBe('1:02:03');
	expect(timestamp(5_000)).toBe('0:05');
});

test('sizes and counts', () => {
	expect(bytes(999)).toBe('999 bytes');
	expect(bytes(1_500_000)).toBe('1.5 MB');
	expect(bytes(345_000_000)).toBe('345 MB');
	expect(count(1, 'book')).toBe('1 book');
	expect(count(0, 'book')).toBe('0 books');
});

test('devices', () => {
	const edge =
		'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36 Edg/131.0';
	expect(device(edge)).toBe('Edge on Windows');
	expect(device('curl/8.0')).toBe('curl/8.0');
});

test('names keep their commas', () => {
	expect(splitNames('Le Guin, Ursula K.; Ann Lee;')).toEqual(['Le Guin, Ursula K.', 'Ann Lee']);
});

test('a binding never changes', () => {
	expect(clothColour('Dune')).toBe(clothColour('Dune'));
});
