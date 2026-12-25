import { describe, expect, it } from 'vitest';
import { drafts, editableTime, moved, parseTime, toChapters } from './audiobook.ts';

describe('times', () => {
	it('reads back what it writes', () => {
		for (const ms of [0, 7, 1_500, 61_000, 3_723_250, 36_000_000]) {
			expect(parseTime(editableTime(ms))).toBe(ms);
		}
		expect(editableTime(3_723_500)).toBe('1:02:03.5');
		expect(parseTime('90')).toBe(90_000);
	});

	it('refuses what is not a time', () => {
		for (const text of ['', 'x', '-1', '1:70', '1:2:3:4', '1.5:00', '1:', '1.2345']) {
			expect(parseTime(text), text).toBeUndefined();
		}
	});
});

describe('chapter fields', () => {
	const chapters = [
		{ title: 'a', start_ms: 0, end_ms: 1000 },
		{ title: 'b', start_ms: 1000, end_ms: 1500 }
	];

	it('leaves out ends that the next chapter gives', () => {
		expect(drafts(chapters, 2000).map((d) => d.end)).toEqual(['', '0:01.5']);
	});

	it('names the chapter it cannot send', () => {
		expect(toChapters([{ title: 'a', start: 'soon', end: '' }])).toEqual({
			error: "Chapter 1 has a time that can't be read. Write it like 1:02:03."
		});
		expect(toChapters([{ title: ' ', start: '0', end: '' }])).toEqual({
			error: 'Chapter 1 needs a name.'
		});
	});

	it('moves within the list only', () => {
		expect(moved([1, 2, 3], 0, -1)).toEqual([1, 2, 3]);
		expect(moved([1, 2, 3], 0, 1)).toEqual([2, 1, 3]);
	});
});
