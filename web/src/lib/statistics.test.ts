import { describe, expect, it } from 'vitest';
import { periods, startOf } from './statistics.ts';

const days = [
	{ day: '2025-12-31', listened_ms: 1 },
	{ day: '2026-03-01', listened_ms: 10 },
	{ day: '2026-03-02', listened_ms: 100 },
	{ day: '2026-03-10', listened_ms: 1000 }
];

describe('periods', () => {
	it('starts weeks on Monday and months on the first', () => {
		expect(startOf('2026-03-01', 'week')).toBe('2026-02-23');
		expect(startOf('2026-03-02', 'week')).toBe('2026-03-02');
		expect(startOf('2026-03-31', 'month')).toBe('2026-03-01');
	});

	it('shows quiet periods as zero and ends with today', () => {
		const daily = periods(days, '2026-03-10', 'day');
		expect(daily).toHaveLength(14);
		expect(daily.at(-1)).toEqual({ start: '2026-03-10', ms: 1000 });
		expect(daily.at(-2)).toEqual({ start: '2026-03-09', ms: 0 });

		const weekly = periods(days, '2026-03-10', 'week');
		expect(weekly.slice(-3).map((p) => p.ms)).toEqual([10, 100, 1000]);

		const monthly = periods(days, '2026-03-10', 'month');
		expect(monthly[0]).toEqual({ start: '2025-04-01', ms: 0 });
		expect(monthly.slice(-3).map((p) => p.ms)).toEqual([0, 0, 1110]);
		expect(monthly.find((p) => p.start === '2025-12-01')?.ms).toBe(1);
	});
});
