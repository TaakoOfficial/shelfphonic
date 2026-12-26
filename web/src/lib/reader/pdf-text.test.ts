import { expect, it } from 'vitest';
import { locate, describe as words } from './anchor.ts';
import { pageText } from './pdf-text.ts';

it("counts a line's end as a space, and passes over marks of structure", () => {
	const items = [
		{ str: 'The quiet', hasEOL: true },
		{ type: 'beginMarkedContent' },
		{ str: '', hasEOL: true },
		{ str: 'river ran on.', hasEOL: false }
	];
	const text = pageText(items);
	expect(text).toBe('The quiet  river ran on.');
	const place = words(text, 4, 16);
	expect(place.quote).toBe('quiet  river');
	expect(locate(text, place)).toEqual({ start: 4, end: 16 });
});
