import { describe, expect, it } from 'vitest';
import { condition, summary } from './smart.ts';

describe('smart collection rules', () => {
	it('reads as a sentence, with groups in brackets', () => {
		expect(
			summary({
				match: 'all',
				conditions: [{ field: 'progress', op: 'is_not', value: 'finished' }],
				groups: [
					{
						match: 'any',
						conditions: [
							{ field: 'genre', op: 'is', value: 'Gothic' },
							{ field: 'added', op: 'within_days', value: '30' }
						]
					}
				]
			})
		).toBe('Your progress is not Finished and (Genre is Gothic or Added in the last 30 days)');
	});

	it('starts a condition with a value that can be saved where there is a list', () => {
		expect(condition('format')).toEqual({ field: 'format', op: 'is', value: 'audiobook' });
		expect(condition('added').op).toBe('within_days');
	});
});
