import { api, ApiError, ok, type Progress } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';

interface Entry {
	position_ms: number;
	finished?: boolean;
	/** When it was true, by this device's clock. Only ever compared with that same clock. */
	at: number;
}
type Entries = Record<string, Entry>;

/**
 * Positions the server has not confirmed yet. They are kept in the browser, so listening
 * without a connection, or closing the tab, loses nothing.
 */
class Outbox {
	#memory: Entries = {};
	#sending: Promise<void> | undefined;
	/** Called with what the server holds after each report. */
	onSaved: (editionId: string, progress: Progress) => void = () => {};

	#key = () => `progress:${session.user?.id}`;

	#read(): Entries {
		try {
			return JSON.parse(localStorage.getItem(this.#key()) ?? '{}') as Entries;
		} catch {
			return this.#memory;
		}
	}

	#write(entries: Entries) {
		this.#memory = entries;
		try {
			localStorage.setItem(this.#key(), JSON.stringify(entries));
		} catch {
			/* storage is blocked or full; memory has to do */
		}
	}

	has(editionId: string): boolean {
		return editionId in this.#read();
	}

	report(editionId: string, position: number, finished?: boolean): Promise<void> {
		const entry: Entry = { position_ms: Math.round(position), finished, at: Date.now() };
		this.#write({ ...this.#read(), [editionId]: entry });
		return this.flush();
	}

	/** Sends one report at a time, so that they arrive in order. */
	flush(): Promise<void> {
		this.#sending ??= this.#send().finally(() => (this.#sending = undefined));
		return this.#sending;
	}

	async #send() {
		for (;;) {
			const next = Object.entries(this.#read())[0];
			if (!session.user || !next) return;
			const [id, { position_ms, finished, at }] = next;
			let saved: Progress | undefined;
			try {
				saved = await ok(
					api.PUT('/api/v1/editions/{id}/progress', {
						params: { path: { id } },
						body: { position_ms, finished, age_ms: Math.max(0, Date.now() - at) },
						keepalive: true // Finishes even if the page is being closed.
					})
				);
			} catch (error) {
				// Gone or refused for good: forget it. Otherwise keep it for the next attempt.
				if (!(error instanceof ApiError) || ![403, 404, 422].includes(error.status)) return;
			}
			const rest = this.#read();
			// Something newer may have been added while this was on its way.
			if (rest[id]?.at === at) {
				delete rest[id];
				this.#write(rest);
			}
			if (saved) this.onSaved(id, saved);
		}
	}
}

export const outbox = new Outbox();
