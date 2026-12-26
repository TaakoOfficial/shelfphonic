/**
 * Changes to highlights, notes and bookmarks that the server has not confirmed yet: what is
 * queued, how two changes to one thing become one, and what a list looks like with them.
 * See docs/decisions/0034-annotations.md. Nothing here touches the browser.
 */
import type { components } from '../api/schema.d.ts';

type Schemas = components['schemas'];
type Annotation = Schemas['Annotation'];
type Mark = Schemas['Bookmark'];
type NewAnnotation = Schemas['NewAnnotation'];
type Colour = Schemas['Colour'];

export type Op =
	| {
			do: 'add';
			edition: string;
			id: string;
			body: NewAnnotation;
			/** By this device's clock, for the list until the server has one. */
			made: number;
			/** What was first sent, if it has been sent and no answer came. */
			first?: { note: string; colour?: Colour | null };
			rev: number;
	  }
	| {
			do: 'change';
			edition: string;
			id: string;
			note?: string;
			/** The note that was written over. */
			base_note?: string;
			colour?: Colour;
			rev: number;
	  }
	| {
			do: 'remove';
			edition: string;
			id: string;
			/** The version that was removed; nothing if the server never confirmed one. */
			seen?: number;
			rev: number;
	  }
	| {
			do: 'mark';
			edition: string;
			seconds: number;
			title: string;
			/** The name that was changed; nothing for a new bookmark. */
			base?: string;
			/** The `layout` of the edition the second was measured in. */
			layout?: number;
			at: number;
			sent?: boolean;
			rev: number;
	  }
	| {
			do: 'unmark';
			edition: string;
			seconds: number;
			seen?: string;
			layout?: number;
			at: number;
			rev: number;
	  };

/** At most one change waits for each thing, in the order they were first made. */
export type Queue = Record<string, Op>;

export const keyOf = (op: Op): string =>
	op.do === 'mark' || op.do === 'unmark' ? `b:${op.edition}:${op.seconds}` : `a:${op.id}`;

/** A queue with one more change in it. */
export function queued(queue: Queue, next: Op): Queue {
	const key = keyOf(next);
	const before = queue[key];
	const after = before ? combine(before, next) : next;
	const result = { ...queue };
	if (after) result[key] = { ...after, rev: (before?.rev ?? 0) + 1 };
	else delete result[key];
	return result;
}

/** One change for two, or null if together they do nothing. */
function combine(before: Op, next: Op): Op | null {
	if (before.do === 'add') {
		if (next.do === 'change') {
			const body = {
				...before.body,
				...(next.note !== undefined && { note: next.note }),
				...(next.colour && { colour: next.colour })
			};
			return { ...before, body };
		}
		// Never sent, so the server need not hear of it.
		if (next.do === 'remove') return before.first ? { ...next, seen: undefined } : null;
		return before;
	}
	if (before.do === 'change') {
		if (next.do === 'change') {
			return {
				...before,
				note: next.note ?? before.note,
				base_note: before.base_note ?? next.base_note,
				colour: next.colour ?? before.colour
			};
		}
		return next;
	}
	if (before.do === 'mark') {
		if (next.do === 'mark') return { ...before, title: next.title, at: next.at };
		if (next.do === 'unmark') {
			const removal = { ...next, layout: before.layout };
			if (before.base !== undefined) return { ...removal, seen: before.base };
			return before.sent ? { ...removal, seen: undefined } : null;
		}
		return before;
	}
	// Marked again where a removal still waits: a change of name, as far as the server goes.
	if (before.do === 'unmark' && next.do === 'mark') return { ...next, base: before.seen };
	return before;
}

/** Notes that a change is on its way, so that it is no longer taken for one never heard of. */
export function sending(queue: Queue, key: string): Queue {
	const op = queue[key];
	if (op?.do === 'add' && !op.first) {
		const first = { note: op.body.note ?? '', colour: op.body.colour };
		return { ...queue, [key]: { ...op, first } };
	}
	if (op?.do === 'mark' && !op.sent) return { ...queue, [key]: { ...op, sent: true } };
	return queue;
}

/**
 * The queue after the server took `sent`, answering with `saved` if it answers with anything.
 * What was changed while that was on its way is left to be sent next.
 */
export function settled(queue: Queue, sent: Op, saved?: Annotation | Mark): Queue {
	const key = keyOf(sent);
	const now = queue[key];
	if (!now) return queue;
	const rest = { ...queue };
	delete rest[key];

	if (sent.do === 'add') {
		const made = saved as Annotation;
		if (now.do === 'remove') {
			const next: Op = { ...now, id: made.id, seen: made.updated_at };
			return { ...rest, [keyOf(next)]: next };
		}
		if (now.do !== 'add' || !now.first) return rest;
		const { note = '', colour } = now.body;
		const noted = note !== now.first.note && note !== made.note;
		const coloured = colour !== now.first.colour && colour !== made.colour;
		if (!noted && !coloured) return rest;
		const next: Op = {
			do: 'change',
			edition: now.edition,
			id: made.id,
			...(noted && { note, base_note: now.first.note }),
			...(coloured && colour && { colour }),
			rev: now.rev
		};
		return { ...rest, [keyOf(next)]: next };
	}
	if (now.rev === sent.rev) return rest;
	if (sent.do === 'change') {
		const changed = saved as Annotation;
		if (now.do === 'remove') return { ...queue, [key]: { ...now, seen: changed.updated_at } };
		if (now.do === 'change' && sent.note !== undefined) {
			// If the server joined another device's note to ours, ours is what was built on.
			return { ...queue, [key]: { ...now, base_note: sent.note } };
		}
		return queue;
	}
	if (sent.do === 'mark') {
		if (now.do === 'mark') {
			return { ...queue, [key]: { ...now, base: (saved as Mark).title, sent: false } };
		}
		if (now.do === 'unmark') return { ...queue, [key]: { ...now, seen: (saved as Mark).title } };
		return queue;
	}
	if (sent.do === 'unmark' && now.do === 'mark') {
		return { ...queue, [key]: { ...now, base: undefined } };
	}
	return queue;
}

/** The order of the book: by chapter or page, then by the place in it. */
export function order(a: Annotation, b: Annotation): number {
	return (
		(a.page ?? a.anchor?.chapter ?? 0) - (b.page ?? b.anchor?.chapter ?? 0) ||
		(a.anchor?.start ?? 0) - (b.anchor?.start ?? 0) ||
		a.created_at - b.created_at
	);
}

/** An edition's annotations as they will be once everything waiting has been sent. */
export function withPending(list: Annotation[], queue: Queue, edition: string): Annotation[] {
	const byId = new Map(list.map((a) => [a.id, a]));
	for (const op of Object.values(queue)) {
		if (op.edition !== edition) continue;
		if (op.do === 'remove') byId.delete(op.id);
		else if (op.do === 'change') {
			const found = byId.get(op.id);
			if (found) {
				const note = op.note?.trim() ?? found.note;
				byId.set(op.id, { ...found, note, colour: op.colour ?? found.colour });
			}
		} else if (op.do === 'add' && !byId.has(op.id)) {
			const { kind, page = null, anchor = null, colour = null, note = '' } = op.body;
			const there = kind === 'bookmark' && page && list.some((a) => marksPage(a, page));
			if (there) continue;
			byId.set(op.id, {
				id: op.id,
				edition_id: edition,
				kind,
				page,
				anchor,
				colour,
				note: note.trim(),
				created_at: op.made,
				updated_at: 0
			});
		}
	}
	return [...byId.values()].sort(order);
}

const marksPage = (a: Annotation, page: number) => a.kind === 'bookmark' && a.page === page;

/** A recording's bookmarks as they will be once everything waiting has been sent. */
export function marksWithPending(list: Mark[], queue: Queue, edition: string): Mark[] {
	const at = new Map(list.map((m) => [m.seconds, m]));
	for (const op of Object.values(queue)) {
		if (op.edition !== edition) continue;
		if (op.do === 'unmark') at.delete(op.seconds);
		else if (op.do === 'mark') {
			at.set(op.seconds, {
				edition_id: edition,
				seconds: op.seconds,
				title: op.title,
				created_at: at.get(op.seconds)?.created_at ?? op.at
			});
		}
	}
	return [...at.values()].sort((a, b) => a.seconds - b.seconds);
}

/**
 * Whether the server refused a change for good, rather than couldn't take it just now. A 403
 * passes: a suspended server answers with it.
 */
export const refused = (status: number) => [404, 409, 422].includes(status);

/** What was written in a change that couldn't be saved, so that it is not lost. */
export function written(op: Op): string {
	if (op.do === 'add') return op.body.note ?? '';
	if (op.do === 'change') return op.note ?? '';
	return op.do === 'mark' ? op.title : '';
}

/** An id for something made here, which the server takes as its own. */
export function newId(): string {
	// `randomUUID` is missing on plain-HTTP addresses other than localhost.
	const bytes = crypto.getRandomValues(new Uint8Array(16));
	return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}
