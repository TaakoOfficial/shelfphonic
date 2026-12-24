/**
 * The highlights, notes and bookmarks of the book being read. They live on the server. A kept
 * copy of the book holds the last list seen, to be read, not changed, without a connection.
 */
import { api, messageOf, ok, unreachable, type Annotation, type Colour } from '#lib/api/client.ts';
import * as store from '#lib/offline/store.ts';
import { session } from '#lib/session.svelte.ts';
import type { components } from '#lib/api/schema.d.ts';

type NewAnnotation = components['schemas']['NewAnnotation'];
type Change = components['schemas']['AnnotationChange'];

export const COLOURS: [Colour, string][] = [
	['yellow', 'Yellow'],
	['green', 'Green'],
	['blue', 'Blue'],
	['pink', 'Pink']
];

/** The order of the book: by chapter or page, then by the place in it. */
function order(a: Annotation, b: Annotation): number {
	return (
		(a.page ?? a.anchor?.chapter ?? 0) - (b.page ?? b.anchor?.chapter ?? 0) ||
		(a.anchor?.start ?? 0) - (b.anchor?.start ?? 0) ||
		a.created_at - b.created_at
	);
}

export class Annotations {
	list = $state.raw<Annotation[]>([]);
	loaded = $state(false);
	/** There is no connection, so nothing can be changed. */
	offline = $state(false);
	/** What went wrong last, in words for a person. */
	error = $state('');

	#edition: string;

	constructor(edition: string) {
		this.#edition = edition;
	}

	async load() {
		const params = { path: { id: this.#edition } };
		try {
			this.#take(await ok(api.GET('/api/v1/editions/{id}/annotations', { params })));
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
				this.list = item.annotations;
				this.loaded = true;
			}
		}
	}

	#take(list: Annotation[]) {
		this.list = list;
		this.loaded = true;
		const user = session.user?.id;
		if (user) {
			void store.rememberAnnotations(user, this.#edition, list).catch(() => undefined);
		}
	}

	async #attempt<T>(work: () => Promise<T>): Promise<T | null> {
		this.error = '';
		try {
			return await work();
		} catch (error) {
			if (unreachable(error)) this.offline = true;
			this.error = messageOf(error);
			return null;
		}
	}

	#put(saved: Annotation) {
		this.#take([...this.list.filter((a) => a.id !== saved.id), saved].sort(order));
	}

	add(body: NewAnnotation): Promise<Annotation | null> {
		return this.#attempt(async () => {
			const params = { path: { id: this.#edition } };
			const saved = await ok(api.POST('/api/v1/editions/{id}/annotations', { params, body }));
			this.#put(saved);
			return saved;
		});
	}

	change(id: string, body: Change): Promise<Annotation | null> {
		return this.#attempt(async () => {
			const params = { path: { id: this.#edition, annotation: id } };
			const saved = await ok(
				api.PATCH('/api/v1/editions/{id}/annotations/{annotation}', { params, body })
			);
			this.#put(saved);
			return saved;
		});
	}

	async remove(id: string): Promise<void> {
		await this.#attempt(async () => {
			const params = { path: { id: this.#edition, annotation: id } };
			const { error, response } = await api.DELETE(
				'/api/v1/editions/{id}/annotations/{annotation}',
				{ params }
			);
			// Gone already is as good as removed.
			if (!response.ok && response.status !== 404) {
				await ok(Promise.resolve({ error, response }));
			}
			this.#take(this.list.filter((a) => a.id !== id));
		});
	}
}
