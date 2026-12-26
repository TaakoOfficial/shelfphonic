import { describe, expect, it } from 'vitest';
import { booksInYear, daysMet, goalOf, minutesOn, readingStreaks } from './goals.ts';

const days = [
	{ day: '2025-12-28', listened_ms: 3_600_000 },
	{ day: '2025-12-31', listened_ms: 1_800_000 },
	{ day: '2026-01-01', listened_ms: 1_799_999 },
	{ day: '2026-01-02', listened_ms: 2_400_000 }
];

describe('goals', () => {
	it('counts only books finished this year', () => {
		const at = (year: number, month: number) => new Date(year, month, 1, 12).getTime();
		expect(booksInYear([at(2026, 0), at(2026, 11), at(2025, 11), at(2027, 0)], '2026-03-01')).toBe(
			2
		);
		expect(booksInYear([], '2026-03-01')).toBe(0);
	});

	it('counts whole minutes, without rounding up to a goal', () => {
		expect(minutesOn(days, '2026-01-01')).toBe(29);
		expect(minutesOn(days, '2026-01-03')).toBe(0);
	});

	it('counts the days of the last week that reached the goal, across a new year', () => {
		expect(daysMet(days, '2026-01-02', 30)).toBe(3);
		expect(daysMet(days, '2026-01-02', 40)).toBe(2);
		expect(daysMet(days, '2026-01-09', 30)).toBe(0);
	});

	it('counts reading streaks by the goal, which today need not have reached yet', () => {
		const read = days.map((d) => ({ day: d.day, read_ms: d.listened_ms }));
		// 31 December, 1 January (a little short of 30 minutes), 2 January.
		expect(readingStreaks(read, '2026-01-02', 29)).toEqual({ current: 3, longest: 3 });
		expect(readingStreaks(read, '2026-01-02', 30)).toEqual({ current: 1, longest: 1 });
		expect(readingStreaks(read, '2026-01-03', 29)).toEqual({ current: 3, longest: 3 });
		expect(readingStreaks(read, '2026-01-04', 29)).toEqual({ current: 0, longest: 3 });
		expect(readingStreaks([], '2026-01-04', 1)).toEqual({ current: 0, longest: 0 });
	});

	it('reads a goal from a field', () => {
		expect(goalOf(' ', 10)).toBeNull();
		expect(goalOf('7', 10)).toBe(7);
		for (const bad of ['0', '11', '2.5', '-1', 'ten']) expect(goalOf(bad, 10)).toBeUndefined();
	});
});
