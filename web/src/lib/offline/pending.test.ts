import { describe, expect, it } from 'vitest';
import {
	keyOf,
	marksWithPending,
	newId,
	queued,
	refused,
	sending,
	settled,
	withPending,
	written,
	type Op,
	type Queue
} from './pending.ts';
import type { components } from '../api/schema.d.ts';

type Annotation = components['schemas']['Annotation'];

const saved = (id: string, more: Partial<Annotation> = {}): Annotation => ({
	id,
	edition_id: 'e',
	kind: 'bookmark',
	page: 1,
	anchor: null,
	colour: null,
	note: '',
	created_at: 1,
	updated_at: 10,
	...more
});
const add = (note = '', page = 1): Op => ({
	do: 'add',
	edition: 'e',
	id: 'x',
	body: { kind: 'bookmark', page, note },
	made: 5,
	rev: 0
});
const change = (note: string, base_note: string): Op => ({
	do: 'change',
	edition: 'e',
	id: 'x',
	note,
	base_note,
	rev: 0
});
const remove = (seen?: number): Op => ({ do: 'remove', edition: 'e', id: 'x', seen, rev: 0 });
const mark = (title: string, base?: string): Op => ({
	do: 'mark',
	edition: 'e',
	seconds: 3,
	title,
	base,
	at: 100,
	rev: 0
});
const unmark = (seen?: string): Op => ({
	do: 'unmark',
	edition: 'e',
	seconds: 3,
	seen,
	at: 200,
	rev: 0
});
const all = (...ops: Op[]) => ops.reduce(queued, {} as Queue);
const only = (queue: Queue) => Object.values(queue);

describe('two changes to one thing', () => {
	it('makes a new one with what was changed before it was sent', () => {
		const [op, ...rest] = only(all(add(), change('words', '')));
		expect(rest).toEqual([]);
		expect(op).toMatchObject({ do: 'add', body: { page: 1, note: 'words' } });
	});

	it('forgets something made and removed before the server heard of it', () => {
		expect(all(add(), remove())).toEqual({});
		expect(all(mark('a'), unmark('a'))).toEqual({});
	});

	it('still removes something that may have reached the server', () => {
		const sent = sending(all(add()), 'a:x');
		expect(only(queued(sent, remove(10)))).toMatchObject([{ do: 'remove', seen: undefined }]);
		const marked = sending(all(mark('a')), 'b:e:3');
		expect(only(queued(marked, unmark('a')))).toMatchObject([{ do: 'unmark' }]);
	});

	it('keeps what the first change was written over', () => {
		const [op] = only(all(change('one', 'start'), change('two', 'one')));
		expect(op).toMatchObject({ note: 'two', base_note: 'start' });
		expect(only(all(change('one', ''), remove(10)))).toMatchObject([{ do: 'remove', seen: 10 }]);
	});

	it('removes a renamed bookmark by the name the server has', () => {
		expect(only(all(mark('new', 'old'), unmark('new')))).toMatchObject([
			{ do: 'unmark', seen: 'old' }
		]);
		expect(only(all(unmark('old'), mark('new')))).toMatchObject([{ do: 'mark', base: 'old' }]);
	});

	it('leaves the order in which things were first changed', () => {
		const queue = all(add(), mark('a'), change('later', ''));
		expect(Object.keys(queue)).toEqual(['a:x', 'b:e:3']);
	});
});

describe('after the server has answered', () => {
	it('takes a sent change out of the queue', () => {
		const queue = sending(all(add('n')), 'a:x');
		expect(settled(queue, queue['a:x']!, saved('x', { note: 'n' }))).toEqual({});
		// A bookmark that was there already, with its own note joined: nothing more to say.
		expect(settled(queue, queue['a:x']!, saved('other', { note: 'theirs\n\n---\n\nn' }))).toEqual(
			{}
		);
	});

	it('sends what was written while the first one was on its way', () => {
		const first = sending(all(add('one')), 'a:x');
		const sent = first['a:x']!;
		const after = queued(first, change('two', 'one'));
		expect(only(settled(after, sent, saved('y', { note: 'one' })))).toMatchObject([
			{ do: 'change', id: 'y', note: 'two', base_note: 'one' }
		]);
		const removed = queued(first, remove());
		expect(only(settled(removed, sent, saved('y')))).toMatchObject([
			{ do: 'remove', id: 'y', seen: 10 }
		]);
	});

	it('does not take an answer lost the first time for one that has everything', () => {
		// Sent, no answer, written again, and then sent: the server keeps what it had.
		let queue = sending(all(add('one')), 'a:x');
		queue = queued(queue, change('two', 'one'));
		const again = queue['a:x']!;
		expect(only(settled(queue, again, saved('x', { note: 'one' })))).toMatchObject([
			{ do: 'change', note: 'two', base_note: 'one' }
		]);
	});

	it('moves later changes on to the new version', () => {
		const queue = all(change('one', ''));
		const sent = queue['a:x']!;
		const later = queued(queue, change('two', 'one'));
		expect(settled(later, sent, saved('x', { note: 'one' }))['a:x']).toMatchObject({
			note: 'two',
			base_note: 'one'
		});
		const gone = queued(queue, remove(1));
		expect(settled(gone, sent, saved('x', { updated_at: 44 }))['a:x']).toMatchObject({
			do: 'remove',
			seen: 44
		});
		const marked = all(mark('a'));
		const renamed = queued(marked, mark('b'));
		const theirs = { edition_id: 'e', seconds: 3, title: 'other / a', created_at: 1 };
		expect(settled(renamed, marked['b:e:3']!, theirs)['b:e:3']).toMatchObject({
			title: 'b',
			base: 'other / a'
		});
	});
});

describe('what is shown while changes wait', () => {
	it('lays them over what the server has, in the order of the book', () => {
		const list = [saved('a', { page: 2 }), saved('b', { page: 3, note: 'old' })];
		const queue = all(
			add(' new ', 1),
			{ do: 'change', edition: 'e', id: 'b', note: 'mine', rev: 0 },
			{ do: 'remove', edition: 'e', id: 'a', rev: 0 },
			{ do: 'remove', edition: 'another', id: 'c', rev: 0 }
		);
		const shown = withPending(list, { ...queue }, 'e');
		expect(shown.map((a) => [a.id, a.note])).toEqual([
			['x', 'new'],
			['b', 'mine']
		]);
		expect(shown[0]!.updated_at).toBe(0);
	});

	it('shows one bookmark for a page another device marked too', () => {
		expect(withPending([saved('a')], all(add()), 'e')).toHaveLength(1);
	});

	it('does the same for a recording', () => {
		const list = [{ edition_id: 'e', seconds: 9, title: 'Nine', created_at: 1 }];
		const queue = all(mark('Three'), { ...unmark('Nine'), seconds: 9 } as Op);
		expect(marksWithPending(list, queue, 'e').map((m) => m.title)).toEqual(['Three']);
	});
});

it('knows a refusal from a passing trouble, and keeps what was written', () => {
	expect([404, 409, 422].every(refused)).toBe(true);
	expect([0, 401, 403, 429, 500, 503].some(refused)).toBe(false);
	expect(written(add('a note'))).toBe('a note');
	expect(written(change('changed', ''))).toBe('changed');
	expect(written(mark('name'))).toBe('name');
	expect(keyOf(unmark())).toBe('b:e:3');
	expect(newId()).toMatch(/^[0-9a-f]{32}$/);
});
