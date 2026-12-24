import { beforeEach, describe, expect, it, vi } from 'vitest';

const stored = new Map<string, string>();
vi.stubGlobal('localStorage', {
	getItem: (key: string) => stored.get(key) ?? null,
	setItem: (key: string, value: string) => void stored.set(key, value)
});
vi.stubGlobal('addEventListener', () => {});
const { queue } = await import('./queue.svelte.ts');
const { session } = await import('./session.svelte.ts');

const item = (id: string) => ({ kind: 'audiobook' as const, id, page: id, title: id, by: '' });
const ids = () => queue.items.map((i) => i.id);

describe('the play queue', () => {
	beforeEach(() => {
		stored.clear();
		session.user = { id: 'me' } as NonNullable<typeof session.user>;
		queue.clear();
	});

	it('keeps order, holds each thing once and reorders', () => {
		for (const id of ['a', 'b', 'c', 'a']) queue.add(item(id));
		expect(ids()).toEqual(['a', 'b', 'c']);
		queue.move('c', -1);
		expect(ids()).toEqual(['a', 'c', 'b']);
		queue.move('a', -1);
		queue.move('b', 1);
		expect(ids()).toEqual(['a', 'c', 'b']);
		queue.remove('c');
		expect(ids()).toEqual(['a', 'b']);
	});

	it('belongs to one account, and survives what is not a queue', () => {
		queue.add(item('a'));
		session.user = { id: 'other' } as NonNullable<typeof session.user>;
		expect(ids()).toEqual([]);
		stored.set('queue:other', '[{"kind":"film"},null,3]');
		queue.add(item('b'));
		expect(ids()).toEqual(['b']);
		session.user = { id: 'me' } as NonNullable<typeof session.user>;
		expect(ids()).toEqual(['a']);
		stored.set('queue:me', 'not json');
		queue.add(item('c'));
		expect(ids()).toContain('c');
	});

	it('stops growing', () => {
		for (let i = 0; i < 200; i++) queue.add(item(`${i}`));
		expect(queue.add(item('one more'))).toBe(false);
		expect(queue.items).toHaveLength(200);
	});
});
