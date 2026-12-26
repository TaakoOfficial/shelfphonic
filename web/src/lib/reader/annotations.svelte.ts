/**
 * The highlights, notes and bookmarks of the book being read: what the server holds, with what
 * still waits to be sent. A kept copy of the book holds the last list seen, so that they can be
 * read and changed without a connection.
 */
import { api, messageOf, ok, unreachable, type Annotation, type Colour } from '#lib/api/client.ts';
import { newId, order, withPending, type Op } from '#lib/offline/pending.ts';
import * as store from '#lib/offline/store.ts';
import { sync, type Confirmed } from '#lib/offline/sync.svelte.ts';
import { SvelteSet } from 'svelte/reactivity';
import { session } from '#lib/session.svelte.ts';
import type { components } from '#lib/api/schema.d.ts';

type NewAnnotation = components['schemas']['NewAnnotation'];

export const COLOURS: [Colour, string][] = [
	['yellow', 'Yellow'],
	['green', 'Green'],
	['blue', 'Blue'],
	['pink', 'Pink']
];

export class Annotations {
	/** What the server is known to hold. */
	#confirmed = $state.raw<Annotation[]>([]);
	loaded = $state(false);
	/** There is no connection, so changes wait on this device. */
	offline = $state(false);
	/** Why the list couldn't be had, in words for a person. */
	error = $state('');

	#edition: string;
	/** As it will be once everything waiting has been sent. */
	list: Annotation[] = $derived.by(() => withPending(this.#confirmed, sync.queue, this.#edition));

	constructor(edition: string) {
		this.#edition = edition;
	}

	/** Those with a change that the server hasn't had yet. */
	waiting: ReadonlySet<string> = $derived.by(
		() => new SvelteSet(Object.values(sync.queue).flatMap((op) => ('id' in op ? [op.id] : [])))
	);

	get problems() {
		return sync.problems.filter((p) => p.edition === this.#edition);
	}

	/** Takes up what is sent from here on. Returns how to stop. */
	follow(): () => void {
		return sync.listen((confirmed) => this.#confirm(confirmed));
	}

	#confirm({ edition, saved, removed }: Confirmed) {
		if (edition !== this.#edition) return;
		if (saved) {
			this.#confirmed = [...this.#confirmed.filter((a) => a.id !== saved.id), saved].sort(order);
		} else if (removed) {
			this.#confirmed = this.#confirmed.filter((a) => a.id !== removed);
		} else void this.#fetch().catch(() => undefined);
	}

	async #fetch() {
		const params = { path: { id: this.#edition } };
		const list = await ok(api.GET('/api/v1/editions/{id}/annotations', { params }));
		this.#confirmed = list;
		this.loaded = true;
		const user = session.user?.id;
		if (user) {
			void store.rememberAnnotations(user, this.#edition, list).catch(() => undefined);
		}
	}

	async load() {
		try {
			await sync.flush();
			await this.#fetch();
			this.offline = false;
			this.error = '';
		} catch (error) {
			if (!unreachable(error)) {
				this.error = messageOf(error);
				return;
			}
			this.offline = true;
			const item = await store.item(this.#edition).catch(() => undefined);
			if (item && item.owner === session.user?.id && item.annotations) {
				this.#confirmed = item.annotations;
				this.loaded = true;
			}
		}
	}

	/**
	 * Queues a change and sends it if it can. Gives back the server's answer, null if it was
	 * refused, and undefined while it waits.
	 */
	async #put(op: Op): Promise<Annotation | null | undefined> {
		let answer: Annotation | null | undefined;
		const stop = sync.listen(({ from, saved, removed }) => {
			if ('id' in from && 'id' in op && from.id === op.id) {
				answer = saved ?? (removed ? undefined : null);
			}
		});
		await sync.put(op);
		stop();
		return answer;
	}

	async add(body: NewAnnotation): Promise<Annotation | null> {
		const id = newId();
		const edition = this.#edition;
		const answer = await this.#put({ do: 'add', edition, id, body, made: Date.now(), rev: 0 });
		return answer === undefined ? (this.list.find((a) => a.id === id) ?? null) : answer;
	}

	/** True unless the server refused. */
	async change(id: string, body: { note?: string; colour?: Colour }): Promise<boolean> {
		const current = this.list.find((a) => a.id === id);
		if (!current) return false;
		const base_note = body.note === undefined ? undefined : current.note;
		const op: Op = { do: 'change', edition: this.#edition, id, ...body, base_note, rev: 0 };
		return (await this.#put(op)) !== null;
	}

	async remove(id: string): Promise<void> {
		const seen = this.list.find((a) => a.id === id)?.updated_at || undefined;
		await this.#put({ do: 'remove', edition: this.#edition, id, seen, rev: 0 });
	}

	dismiss(problem: string) {
		sync.dismiss(problem);
	}
}
