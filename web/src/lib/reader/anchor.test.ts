import { describe as group, expect, it } from 'vitest';
import { describe, describeAt, locate, sentences, trimmed } from './anchor.ts';

const text = 'It was the best of times. The cat sat. Then the cat sat again, at last.';

group('a place in a chapter', () => {
	it('is found where it was', () => {
		const words = describe(text, 26, 37);
		expect(words.quote).toBe('The cat sat');
		expect(locate(text, words)).toEqual({ start: 26, end: 37 });
	});

	it('is found again after the text before it changes', () => {
		const words = describe(text, 26, 37);
		expect(locate(`A new preface. ${text}`, words)).toEqual({ start: 41, end: 52 });
	});

	it('tells repeats apart by what surrounds them', () => {
		const second = text.lastIndexOf('cat');
		const words = describe(text, second, second + 3);
		expect(locate(`More. ${text}`, words)?.start).toBe(second + 6);
	});

	it('is not guessed at when the words or their surroundings are gone', () => {
		expect(locate('Something else entirely.', describe(text, 26, 37))).toBeNull();
		// The same short word elsewhere is not the same place.
		expect(locate('A dog and a cat', describe(text, 30, 33))).toBeNull();
	});

	it('keeps a bookmark by the words that follow it', () => {
		const words = describeAt(text, 26);
		expect([words.start, words.end]).toEqual([26, 26]);
		expect(locate(`Added. ${text}`, words)).toEqual({ start: 33, end: 33 });
		expect(locate('', describeAt('', 0))).toEqual({ start: 0, end: 0 });
	});

	it('never cuts a character in half', () => {
		const faces = `${'😀'.repeat(40)}word${'😀'.repeat(40)}`;
		for (const words of [describe(faces, 80, 84), describeAt(faces, 1)]) {
			for (const part of [words.quote, words.prefix, words.suffix]) {
				expect(part.isWellFormed()).toBe(true);
			}
		}
	});

	it('splits a paragraph into sentences and trims a selection', () => {
		expect(sentences(' One here. Two there. ', 10).map((s) => [s.start, s.text])).toEqual([
			[11, 'One here.'],
			[21, 'Two there.']
		]);
		expect(trimmed('  a  ', 0, 5)).toEqual({ start: 2, end: 3 });
		expect(trimmed('   ', 0, 3)).toBeNull();
	});
});
