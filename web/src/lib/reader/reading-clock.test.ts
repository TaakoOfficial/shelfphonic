import { describe, expect, test } from 'vitest';
import { IDLE_MS, ReadingClock } from './reading-clock.ts';

describe('reading time', () => {
	test('counts between actions that are close together', () => {
		const clock = new ReadingClock();
		clock.act(1000);
		expect(clock.read).toBe(0);
		clock.act(61_000);
		clock.act(61_000 + IDLE_MS);
		expect(clock.read).toBe(60_000 + IDLE_MS);
	});

	test('a page left open counts for nothing', () => {
		const clock = new ReadingClock();
		clock.act(0);
		clock.act(IDLE_MS + 1);
		expect(clock.read).toBe(0);
		// Reading goes on from there.
		clock.act(IDLE_MS + 5001);
		expect(clock.read).toBe(5000);
	});

	test('looking away ends the stretch', () => {
		const clock = new ReadingClock();
		clock.act(0);
		clock.stop();
		clock.act(1000);
		expect(clock.read).toBe(0);
		clock.act(3000);
		expect(clock.read).toBe(2000);
	});

	test('a clock set back takes nothing away', () => {
		const clock = new ReadingClock();
		clock.act(10_000);
		clock.act(5000);
		expect(clock.read).toBe(0);
		clock.act(6000);
		expect(clock.read).toBe(1000);
	});
});
