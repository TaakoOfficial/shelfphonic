/**
 * Sends changes to highlights, notes and bookmarks, at once when there is a connection and
 * later when there isn't. The queue is in the browser's storage, so closing the tab loses
 * nothing. What can't be saved is said, with what was written.
 */
import {
	api,
	ApiError,
	ok,
	toError,
	type Annotation,
	type Mark,
	messageOf
} from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';
import {
	keyOf,
	queued,
	refused,
	sending,
	settled,
	written,
	type Op,
	type Queue
} from './pending.ts';
import * as store from './store.ts';

/** A change that was refused, kept until the person has seen it. */
export interface Problem {
	id: string;
	edition: string;
	message: string;
	/** What had been written. */
	text: string;
}

/** What the server has confirmed, for whoever shows it. `from` is the change that was sent. */
export interface Confirmed {
	edition: string;
	from: Op;
	saved?: Annotation;
	removed?: string;
	mark?: Mark;
	unmarked?: number;
}

class Sync {
	/** Grows with every change to what waits, so that pages follow. */
	#version = $state(0);
	#memory: Record<string, string> = {};
	#sending: Promise<void> = Promise.resolve();
	#listeners = new Set<(confirmed: Confirmed) => void>();

	constructor() {
		// Another tab queued or sent something.
		globalThis.addEventListener?.('storage', () => this.#version++);
	}

	#read<T>(kind: string, fallback: T): T {
		const key = `${kind}:${session.user?.id}`;
		try {
			return JSON.parse(localStorage.getItem(key) ?? this.#memory[key] ?? 'null') ?? fallback;
		} catch {
			return JSON.parse(this.#memory[key] ?? 'null') ?? fallback;
		}
	}

	#write(kind: string, value: unknown) {
		const key = `${kind}:${session.user?.id}`;
		const text = JSON.stringify(value);
		try {
			localStorage.setItem(key, text);
			delete this.#memory[key];
		} catch {
			// Storage is blocked or full; memory has to do, until the tab is closed.
			this.#memory[key] = text;
		}
		this.#version++;
	}

	get queue(): Queue {
		void this.#version;
		return this.#read<Queue>('marks', {});
	}

	get problems(): Problem[] {
		void this.#version;
		return this.#read<Problem[]>('mark-problems', []);
	}

	dismiss(id: string) {
		this.#write(
			'mark-problems',
			this.problems.filter((p) => p.id !== id)
		);
	}

	listen(listener: (confirmed: Confirmed) => void): () => void {
		this.#listeners.add(listener);
		return () => this.#listeners.delete(listener);
	}

	/** Queues a change and tries to send it. Resolves when that has been tried. */
	put(op: Op): Promise<void> {
		this.#write('marks', queued(this.#read<Queue>('marks', {}), op));
		return this.flush();
	}

	/** Sends what waits, oldest first, until it is all gone or the server can't be reached. */
	flush(): Promise<void> {
		this.#sending = this.#sending.then(async () => {
			const locks = globalThis.navigator?.locks;
			// Only one tab sends, or one change could go twice out of order.
			await (locks ? locks.request('shelfphonic-marks', () => this.#drain()) : this.#drain()).catch(
				() => undefined
			);
		});
		return this.#sending;
	}

	async #drain() {
		const user = session.user?.id;
		while (user && session.user?.id === user) {
			const before = this.#read<Queue>('marks', {});
			const key = Object.keys(before)[0];
			if (!key) return;
			const marked = sending(before, key);
			if (marked !== before) this.#write('marks', marked);
			const op = before[key]!;
			try {
				const confirmed = await this.#send(op);
				if (session.user?.id !== user) return;
				// Kept first, so that the change is never missing from what is shown.
				await this.#keep(user, confirmed);
				for (const listener of this.#listeners) listener(confirmed);
				const after = this.#read<Queue>('marks', {});
				this.#write('marks', settled(after, op, confirmed.saved ?? confirmed.mark));
			} catch (error) {
				if (session.user?.id !== user) return;
				if (!(error instanceof ApiError) || !refused(error.status)) return;
				this.#refuse(op, error);
			}
		}
	}

	#refuse(op: Op, error: ApiError) {
		const after = this.#read<Queue>('marks', {});
		const key = keyOf(op);
		const latest = after[key] ?? op;
		delete after[key];
		this.#write('marks', after);
		const why =
			error.code === 'annotation_not_found'
				? 'It was removed on another device, so your change was not saved.'
				: messageOf(error);
		const problem = { id: `${key}:${Date.now()}`, edition: op.edition, message: why };
		const problems = [...this.problems, { ...problem, text: written(latest) }];
		this.#write('mark-problems', problems.slice(-50));
		// What is shown may be behind the server, which is why it refused.
		for (const listener of this.#listeners) listener({ edition: op.edition, from: op });
	}

	async #send(op: Op): Promise<Confirmed> {
		const done = { edition: op.edition, from: op };
		if (op.do === 'add') {
			const params = { path: { id: op.edition } };
			const body = { ...op.body, id: op.id };
			const saved = await ok(api.POST('/api/v1/editions/{id}/annotations', { params, body }));
			return { ...done, saved };
		}
		if (op.do === 'change') {
			const params = { path: { id: op.edition, annotation: op.id } };
			const { note, base_note, colour } = op;
			const body = { note, base_note, colour };
			const path = '/api/v1/editions/{id}/annotations/{annotation}';
			return { ...done, saved: await ok(api.PATCH(path, { params, body })) };
		}
		if (op.do === 'remove') {
			const params = { path: { id: op.edition, annotation: op.id }, query: { seen: op.seen } };
			const result = await api
				.DELETE('/api/v1/editions/{id}/annotations/{annotation}', { params })
				.catch(() => undefined);
			this.#gone(result, 'annotation_not_found');
			return { ...done, removed: op.id };
		}
		const age_ms = Math.max(0, Date.now() - op.at);
		const path = { id: op.edition, seconds: op.seconds };
		if (op.do === 'mark') {
			const params = { path };
			const body = { title: op.title, base: op.base, layout: op.layout, age_ms };
			const route = '/api/v1/editions/{id}/bookmarks/{seconds}';
			return { ...done, mark: await ok(api.PUT(route, { params, body })) };
		}
		const params = { path, query: { seen: op.seen, layout: op.layout, age_ms } };
		const result = await api
			.DELETE('/api/v1/editions/{id}/bookmarks/{seconds}', { params })
			.catch(() => undefined);
		this.#gone(result, 'bookmark_not_found');
		return { ...done, unmarked: op.seconds };
	}

	/** Gone already is as good as removed. A missing book is not the same thing. */
	#gone(result: { error?: unknown; response: Response } | undefined, already: string) {
		if (!result) throw new ApiError("The server can't be reached.", 'offline', 0);
		if (result.response.ok) return;
		const error = toError(result.error, result.response.status);
		if (error.code !== already) throw error;
	}

	/** Takes what was confirmed into the copy kept on this device, if there is one. */
	async #keep(user: string, { edition, saved, removed, mark, unmarked }: Confirmed) {
		await store
			.change(edition, (item) => {
				if (item.owner !== user) return;
				if (item.annotations) {
					if (saved) {
						item.annotations = [...item.annotations.filter((a) => a.id !== saved.id), saved];
					}
					if (removed) item.annotations = item.annotations.filter((a) => a.id !== removed);
				}
				if (item.bookmarks) {
					const at = mark?.seconds ?? unmarked;
					if (at !== undefined) item.bookmarks = item.bookmarks.filter((m) => m.seconds !== at);
					if (mark) item.bookmarks = [...item.bookmarks, mark];
				}
			})
			.catch(() => undefined);
	}
}

export const sync = new Sync();
