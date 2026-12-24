import { describe, expect, it } from 'vitest';
import { following, numbersOf } from './series.ts';

const book = (id: string, sequence: string | null) => ({
	id,
	series: [{ id: 's', name: 'Series', sequence }]
});
const books = [
	book('one', '1'),
	book('two-and-a-half', '2.5'),
	book('two', '2'),
	book('omnibus', '3-5'),
	book('six', '6'),
	book('extra', null)
];
const after = (work: string, sequence: string | null, adjacent = false) =>
	following(books, 's', { work, sequence }, adjacent).map((f) => f.book.id);

describe('what follows in a series', () => {
	it('reads numbers, ranges and nothing at all', () => {
		expect(['2.5', '1-3', ' 4 ', 'Prequel', null].map(numbersOf)).toEqual([
			[2.5, 2.5],
			[1, 3],
			[4, 4],
			null,
			null
		]);
	});

	it('goes by number, nearest first', () => {
		expect(after('one', '1')).toEqual(['two', 'two-and-a-half', 'omnibus', 'six']);
	});

	it('leaves out what an omnibus already held', () => {
		expect(after('omnibus', '3-5')).toEqual(['six']);
		expect(after('mine', '1-2')).toEqual(['two-and-a-half', 'omnibus', 'six']);
	});

	it('guesses nothing from a book without a number', () => {
		expect(after('extra', null)).toEqual([]);
	});

	it('passes over nothing when not every book is known', () => {
		const kept = [book('three', '3'), book('five', '5')];
		const next = (sequence: string) =>
			following(kept, 's', { work: 'mine', sequence }, true).map((f) => f.book.id);
		expect(next('1')).toEqual([]);
		expect(next('2')).toEqual(['three']);
	});
});
