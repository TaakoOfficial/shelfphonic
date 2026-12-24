/**
 * What the listener has lined up to play next. Kept in the browser, one queue to an account, so
 * it survives a reload and needs no connection.
 */
import { session } from '#lib/session.svelte.ts';

export interface QueueItem {
	kind: 'audiobook' | 'episode';
	/** The edition or episode. */
	id: string;
	/** The book or podcast it belongs to. */
	page: string;
	title: string;
	by: string;
}

/** More than anyone lines up, and little enough to fit what a browser stores. */
const MOST = 200;

const isItem = (value: unknown): value is QueueItem => {
	const item = value as Partial<QueueItem> | null;
	return (
		(item?.kind === 'audiobook' || item?.kind === 'episode') &&
		[item.id, item.page, item.title, item.by].every((v) => typeof v === 'string')
	);
};

class Queue {
	/** Raised at each change, since storage itself can't be watched. */
	#version = $state(0);
	#memory = new Map<string, QueueItem[]>();
	items = $derived.by(() => {
		void this.#version;
		return this.#read(session.user?.id);
	});

	constructor() {
		// Another tab changed it.
		addEventListener('storage', () => this.#version++);
	}

	#read(user: string | undefined): QueueItem[] {
		if (!user) return [];
		try {
			const stored: unknown = JSON.parse(localStorage.getItem(`queue:${user}`) ?? '[]');
			return Array.isArray(stored) ? stored.filter(isItem) : [];
		} catch {
			return this.#memory.get(user) ?? [];
		}
	}

	#change(edit: (items: QueueItem[]) => QueueItem[]) {
		const user = session.user?.id;
		if (!user) return;
		const next = edit(this.#read(user));
		this.#memory.set(user, next);
		try {
			localStorage.setItem(`queue:${user}`, JSON.stringify(next));
		} catch {
			/* storage is blocked or full; memory has to do */
		}
		this.#version++;
	}

	has(id: string): boolean {
		return this.items.some((i) => i.id === id);
	}

	/** At the end. False if the queue is full. Something already in it stays where it is. */
	add(item: QueueItem): boolean {
		if (this.has(item.id)) return true;
		if (this.items.length >= MOST) return false;
		this.#change((items) => [...items, item]);
		return true;
	}

	remove(id: string) {
		if (this.has(id)) this.#change((items) => items.filter((i) => i.id !== id));
	}

	/** One place earlier or later. */
	move(id: string, by: 1 | -1) {
		this.#change((items) => {
			const from = items.findIndex((i) => i.id === id);
			const to = from + by;
			if (from < 0 || to < 0 || to >= items.length) return items;
			const next = [...items];
			[next[from], next[to]] = [next[to]!, next[from]!];
			return next;
		});
	}

	clear() {
		this.#change(() => []);
	}
}

export const queue = new Queue();
