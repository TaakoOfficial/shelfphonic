import { describe, expect, it } from 'vitest';
import {
	epubAt,
	epubFraction,
	epubTarget,
	parseEpubLocation,
	parsePage,
	resolvePath,
	spreadAt
} from './position.ts';

describe('places in a book', () => {
	it('reads saved locations and survives odd ones', () => {
		expect(parseEpubLocation('3:120')).toEqual({ chapter: 3, offset: 120 });
		expect(parseEpubLocation('nonsense')).toEqual({ chapter: 0, offset: 0 });
		expect(parsePage('4', 10)).toBe(4);
		expect(parsePage('40', 10)).toBe(10);
		expect(parsePage('x', 10)).toBe(1);
	});

	it('weighs chapters by their size', () => {
		const sizes = [100, 300];
		expect(epubFraction(sizes, 0, 0.5)).toBe(0.125);
		expect(epubFraction(sizes, 1, 1)).toBe(1);
		expect(epubAt(sizes, 0.125)).toEqual({ chapter: 0, within: 0.5 });
		expect(epubAt(sizes, 1)).toEqual({ chapter: 1, within: 1 });
		expect(epubFraction([], 0, 1)).toBe(0);
	});

	it('pairs pages with the cover alone', () => {
		expect(spreadAt(1, 5, true)).toEqual([1]);
		expect(spreadAt(3, 5, true)).toEqual([2, 3]);
		expect(spreadAt(4, 4, true)).toEqual([4]);
		expect(spreadAt(3, 5, false)).toEqual([3]);
	});

	it('follows links inside a book and no others', () => {
		expect(resolvePath('a/text/one.xhtml', '../img/a%20b.png')).toEqual({
			path: 'a/img/a b.png',
			anchor: ''
		});
		expect(resolvePath('a/one.xhtml', '#note')?.anchor).toBe('note');
		expect(resolvePath('a/one.xhtml', '../../../secret')?.path).toBe('secret');
		for (const outside of [
			'http://example.com/x.png',
			'//example.com/x.png',
			'\\\\example.com\\x',
			'javascript:alert(1)',
			'data:text/html,x'
		]) {
			expect(resolvePath('a/one.xhtml', outside)).toBeNull();
		}
	});
});

it('estimates where a place from KOReader lies', () => {
	const sizes = [100, 300];
	expect(epubTarget('1:40', sizes)).toEqual({ chapter: 1, target: { offset: 40 } });
	expect(epubTarget('1:~0.6250', sizes)).toEqual({ chapter: 1, target: { within: 0.5 } });
	expect(epubTarget('~0.1250', sizes)).toEqual({ chapter: 0, target: { within: 0.5 } });
	expect(epubTarget('1:~0.1000', sizes)).toEqual({ chapter: 1, target: { within: 0 } });
	expect(epubTarget('0:~0.9000', sizes)).toEqual({ chapter: 0, target: { within: 0.999 } });
});
