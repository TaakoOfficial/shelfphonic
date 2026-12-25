import { describe, expect, it } from 'vitest';
import { because, moved, type Section } from './home.ts';

const sections: Section[] = [
	{ id: 'continue', hidden: false },
	{ id: 'lists', hidden: true },
	{ id: 'shelves', hidden: false }
];
const ids = (list: Section[]) => list.map((s) => s.id);

describe('moving a section', () => {
	it('swaps it with its neighbour and keeps whether it is hidden', () => {
		expect(ids(moved(sections, 1, -1))).toEqual(['lists', 'continue', 'shelves']);
		expect(ids(moved(sections, 1, 1))).toEqual(['continue', 'shelves', 'lists']);
		expect(moved(sections, 1, 1)[2]?.hidden).toBe(true);
		expect(ids(sections)).toEqual(['continue', 'lists', 'shelves']);
	});

	it('does nothing past either end', () => {
		expect(moved(sections, 0, -1)).toBe(sections);
		expect(moved(sections, 2, 1)).toBe(sections);
	});
});

describe('why a book is suggested', () => {
	const reason = { id: 'x', work_id: 'w', title: 'Emma', name: 'Austen' };
	it('names what it shares and with which of your books', () => {
		expect(because({ ...reason, kind: 'author' })).toBe('By Austen, who also wrote Emma');
		expect(because({ ...reason, kind: 'narrator' })).toBe('Read by Austen, who also read Emma');
		expect(because({ ...reason, kind: 'series' })).toBe('In the Austen series, like Emma');
		expect(because({ ...reason, kind: 'genre' })).toBe('Austen, like Emma');
	});
});
