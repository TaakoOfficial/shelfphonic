import { describe, expect, it } from 'vitest';
import { rewindFor } from './rewind.ts';

const seconds = (n: number) => n * 1000;
const minutes = (n: number) => seconds(n * 60);

describe('stepping back after a pause', () => {
	it('steps further back the longer the pause was', () => {
		const pauses = [0, seconds(59), minutes(1), minutes(10), minutes(60), minutes(24 * 60)];
		expect(pauses.map(rewindFor)).toEqual([0, 0, 5000, 10_000, 20_000, 30_000]);
	});

	it('does nothing for a clock that is behind', () => {
		expect(rewindFor(-minutes(60))).toBe(0);
	});
});
