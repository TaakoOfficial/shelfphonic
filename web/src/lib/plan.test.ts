import { describe, expect, it } from 'vitest';
import { planFacts } from './plan.ts';

const usage = {
	users: 2,
	libraries: 1,
	books: 4,
	storage_bytes: 0,
	library_bytes: 0,
	podcast_bytes: 0,
	font_bytes: 0,
	made_bytes: 0,
	transfer_bytes: 0,
	month: '2026-12'
};

describe('plan limits', () => {
	it('shows use beside each limit, and says where there is none', () => {
		const facts = new Map(
			planFacts({ managed: true, usage, limits: { max_users: 3, max_conversions: 0 } })
		);
		expect(facts.get('Accounts')).toBe('2 of 3');
		expect(facts.get('Libraries')).toBe('1, no limit');
		expect(facts.get('Conversions at once')).toBe('0');
		expect(facts.get('Transfer speed')).toBe('No limit');
	});
});
