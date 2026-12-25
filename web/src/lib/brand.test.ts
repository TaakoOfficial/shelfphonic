import { describe, expect, it } from 'vitest';
import { contrast, on, PANELS, readable, stylesheet } from './brand.ts';

describe('a host colour', () => {
	it('is kept where it can already be read', () => {
		expect(readable('#5641c9', PANELS.light)).toBe('#5641c9');
	});

	it('is moved until it can be read in each theme', () => {
		for (const colour of ['#000000', '#ffffff', '#ffee00', '#102060', '#777777']) {
			for (const panel of Object.values(PANELS)) {
				expect(contrast(readable(colour, panel), panel)).toBeGreaterThanOrEqual(4.5);
			}
			expect(contrast(on(colour), colour)).toBeGreaterThanOrEqual(4.5);
		}
	});

	it('sets both themes', () => {
		expect(stylesheet('#2f6f4f')).toContain(":root[data-theme='light']");
	});
});
