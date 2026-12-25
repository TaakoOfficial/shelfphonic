import { describe, expect, it } from 'vitest';
import { familyOf, FAMILIES, ownChoice } from './settings.svelte.ts';

describe('the chosen font', () => {
	it('puts an uploaded font first, with a serif behind it', () => {
		const id = '01a2aa56-85bd-73bb-b3dd-c7e75e1f3cc6';
		expect(familyOf(ownChoice(id))).toEqual({
			stack: `'own-${id}', ${FAMILIES.serif!.stack}`,
			own: id
		});
		expect(familyOf('mono')).toEqual({ stack: FAMILIES.mono!.stack, own: null });
	});

	it('lets nothing stored on the device into the styles', () => {
		for (const choice of [
			'',
			'constructor',
			'own:',
			"own:x'; } body { display: none",
			'own:../../x',
			'Comic Sans MS'
		]) {
			expect(familyOf(choice)).toEqual({ stack: FAMILIES.serif!.stack, own: null });
		}
	});
});
