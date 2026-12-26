import {
	api,
	ApiError,
	ok,
	type EpisodeListening,
	type ListeningReport,
	type Progress,
	type ReadingProgress,
	type ReadingTime
} from '#lib/api/client.ts';
import * as store from '#lib/offline/store.ts';
import { session } from '#lib/session.svelte.ts';

interface Entry {
	position_ms: number;
	finished?: boolean;
	/** The `layout` of the edition the position was measured in. */
	layout?: number;
	/** When it was true, by this device's clock. Only ever compared with that same clock. */
	at: number;
}

/** A place reached in an ebook or comic. */
interface Read {
	location: string;
	fraction: number;
	finished?: boolean;
	at: number;
}

/** A stretch of listening so far. Times are by this device's clock. */
export type Stretch = Omit<ListeningReport, 'age_ms' | 'began_age_ms'> & {
	began_at: number;
	at: number;
};

/** A position in a podcast episode. */
interface Played extends Entry {
	duration_ms?: number;
}

/** The same as {@link Stretch}, of a podcast episode. */
export type EpisodeStretch = Omit<EpisodeListening, 'age_ms' | 'began_age_ms'> & {
	began_at: number;
	at: number;
};

/** Time spent reading in one stretch so far. */
export type ReadingStretch = Omit<ReadingTime, 'began_age_ms'> & { began_at: number; at: number };

/**
 * Positions, listening and reading time the server has not confirmed yet. They are kept in the
 * browser, so listening or reading without a connection, or closing the tab, loses nothing.
 */
class Outbox {
	#memory: Record<string, unknown> = {};
	#sending: Promise<void> | undefined;
	/** Called with what the server holds after each report of a position. */
	onSaved: (editionId: string, progress: Progress) => void = () => {};

	/** The same for reading. */
	onRead: (editionId: string, progress: ReadingProgress) => void = () => {};

	#read<T>(kind: string): Record<string, T> {
		const key = `${kind}:${session.user?.id}`;
		try {
			return JSON.parse(localStorage.getItem(key) ?? '{}') as Record<string, T>;
		} catch {
			return (this.#memory[key] ?? {}) as Record<string, T>;
		}
	}

	#write<T>(kind: string, entries: Record<string, T>) {
		const key = `${kind}:${session.user?.id}`;
		this.#memory[key] = entries;
		try {
			localStorage.setItem(key, JSON.stringify(entries));
		} catch {
			/* storage is blocked or full; memory has to do */
		}
	}

	/** A copy kept in the browser opens here next time, connection or not. */
	#note(id: string, { at, position_ms, finished = false }: Entry) {
		const user = session.user?.id;
		if (!user) return;
		void store
			.remember(user, id, { progress: { position_ms, finished, updated_at: at } })
			.catch(() => undefined);
	}

	/** A place in this book or episode is still waiting to be sent. */
	pending(id: string): boolean {
		return this.has(id) || this.hasEpisode(id) || this.unsentPlace(id) !== undefined;
	}

	has(editionId: string): boolean {
		return editionId in this.#read('progress');
	}

	report(editionId: string, position: number, finished?: boolean, layout?: number): Promise<void> {
		const entry: Entry = { position_ms: Math.round(position), finished, layout, at: Date.now() };
		this.#write('progress', { ...this.#read('progress'), [editionId]: entry });
		this.#note(editionId, entry);
		return this.flush();
	}

	hasEpisode(episodeId: string): boolean {
		return episodeId in this.#read('episode');
	}

	/** `duration` is the length the player measured, which feeds often get wrong. */
	played(episodeId: string, position: number, duration: number, finished?: boolean): Promise<void> {
		const entry: Played = {
			position_ms: Math.round(position),
			duration_ms: duration > 0 ? Math.round(duration) : undefined,
			finished,
			at: Date.now()
		};
		this.#write('episode', { ...this.#read('episode'), [episodeId]: entry });
		this.#note(episodeId, entry);
		return this.flush();
	}

	heardEpisode(id: string, stretch: EpisodeStretch): Promise<void> {
		this.#write('episode-listening', { ...this.#read('episode-listening'), [id]: stretch });
		return this.flush();
	}

	/** A place in a book that the server has not confirmed yet. */
	unsentPlace(editionId: string): Read | undefined {
		return this.#read<Read>('reading')[editionId];
	}

	reached(editionId: string, place: Omit<Read, 'at'>): Promise<void> {
		const entry: Read = { ...place, at: Date.now() };
		this.#write('reading', { ...this.#read('reading'), [editionId]: entry });
		const { at, location, fraction, finished = fraction >= 1 } = entry;
		const user = session.user?.id;
		if (user) {
			void store
				.remember(user, editionId, { reading: { location, fraction, finished, updated_at: at } })
				.catch(() => undefined);
		}
		return this.flush();
	}

	/** Replaces what was last said about this stretch. */
	heard(id: string, stretch: Stretch): Promise<void> {
		this.#write('listening', { ...this.#read('listening'), [id]: stretch });
		return this.flush();
	}

	/** Replaces what was last said about this stretch of reading. */
	readFor(id: string, stretch: ReadingStretch): Promise<void> {
		this.#write('reading-time', { ...this.#read('reading-time'), [id]: stretch });
		return this.flush();
	}

	/** Sends one report at a time, so that they arrive in order. */
	flush(): Promise<void> {
		this.#sending ??= this.#send().finally(() => (this.#sending = undefined));
		return this.#sending;
	}

	async #send() {
		while (session.user) {
			// Positions first: they are what another device is waiting for.
			const sent =
				(await this.#sendNext<Entry>(
					'progress',
					async (id, { position_ms, finished, layout, at }) => {
						const saved = await ok(
							api.PUT('/api/v1/editions/{id}/progress', {
								params: { path: { id } },
								body: { position_ms, finished, layout, age_ms: Math.max(0, Date.now() - at) },
								keepalive: true // Finishes even if the page is being closed.
							})
						);
						this.onSaved(id, saved);
					}
				)) ??
				(await this.#sendNext<Played>('episode', async (id, { at, ...place }) => {
					const saved = await ok(
						api.PUT('/api/v1/episodes/{id}/progress', {
							params: { path: { id } },
							body: { ...place, age_ms: Math.max(0, Date.now() - at) },
							keepalive: true
						})
					);
					this.onSaved(id, saved);
				})) ??
				(await this.#sendNext<EpisodeStretch>(
					'episode-listening',
					async (id, { began_at, at, ...stretch }) => {
						const age = (then: number) => Math.max(0, Date.now() - then);
						await ok(
							api.PUT('/api/v1/podcast-listening/{id}', {
								params: { path: { id } },
								body: { ...stretch, began_age_ms: age(began_at), age_ms: age(at) },
								keepalive: true
							})
						);
					}
				)) ??
				(await this.#sendNext<Read>('reading', async (id, { at, ...place }) => {
					const saved = await ok(
						api.PUT('/api/v1/editions/{id}/reading', {
							params: { path: { id } },
							body: { ...place, age_ms: Math.max(0, Date.now() - at) },
							keepalive: true
						})
					);
					this.onRead(id, saved);
				})) ??
				(await this.#sendNext<ReadingStretch>(
					'reading-time',
					async (id, { edition_id, day, read_ms, began_at }) => {
						const began_age_ms = Math.max(0, Date.now() - began_at);
						await ok(
							api.PUT('/api/v1/reading-time/{id}', {
								params: { path: { id } },
								body: { edition_id, day, read_ms, began_age_ms },
								keepalive: true
							})
						);
					}
				)) ??
				(await this.#sendNext<Stretch>('listening', async (id, { began_at, at, ...stretch }) => {
					const age = (then: number) => Math.max(0, Date.now() - then);
					await ok(
						api.PUT('/api/v1/listening/{id}', {
							params: { path: { id } },
							body: { ...stretch, began_age_ms: age(began_at), age_ms: age(at) },
							keepalive: true
						})
					);
				}));
			if (!sent) return;
		}
	}

	/**
	 * Sends the oldest entry of one kind. True if there may be more to do, false to try again
	 * later, and undefined if there was none.
	 */
	async #sendNext<T extends { at: number }>(
		kind: string,
		send: (id: string, entry: T) => Promise<void>
	): Promise<boolean | undefined> {
		const next = Object.entries(this.#read<T>(kind))[0];
		if (!next) return undefined;
		const [id, entry] = next;
		try {
			await send(id, entry);
		} catch (error) {
			// Gone or refused for good: forget it. Otherwise keep it for the next attempt.
			if (!(error instanceof ApiError) || ![403, 404, 422].includes(error.status)) return false;
		}
		const rest = this.#read<T>(kind);
		// Something newer may have been added while this was on its way.
		if (rest[id]?.at === entry.at) {
			delete rest[id];
			this.#write(kind, rest);
		}
		return true;
	}
}

export const outbox = new Outbox();
