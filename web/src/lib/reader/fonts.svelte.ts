/**
 * The person's own fonts. They are fetched like any other data and handed to the book's frame
 * as bytes, and a copy is kept with the books for reading without a connection.
 */
import { api, messageOf, ok, unreachable, upload, type Font } from '#lib/api/client.ts';
import * as store from '#lib/offline/store.ts';
import { session } from '#lib/session.svelte.ts';

export const MOST_BYTES = 5 * 1024 * 1024;

/** A file's name without its ending, as the name to start with. */
export function nameOf(file: string): string {
	const bare = file
		.replace(/\.[^.]*$/, '')
		// eslint-disable-next-line no-control-regex
		.replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ')
		.trim();
	return Array.from(bare).slice(0, 80).join('').trim() || 'My font';
}

class Fonts {
	list = $state.raw<Font[]>([]);
	/** The server can't be asked, so fonts can't be added or removed. */
	offline = $state(false);
	/** Why the chosen font isn't being used, or the last change didn't happen. */
	problem = $state('');
	busy = $state(false);

	async load() {
		const user = session.user?.id;
		if (!user) return;
		this.problem = '';
		try {
			this.list = await ok(api.GET('/api/v1/fonts'));
			this.offline = false;
			await store.rememberFonts(user, $state.snapshot(this.list)).catch(() => undefined);
		} catch (error) {
			this.offline = unreachable(error);
			this.list = this.offline ? await store.rememberedFonts(user).catch(() => []) : [];
		}
	}

	async bytes(id: string): Promise<ArrayBuffer> {
		const user = session.user?.id ?? '';
		const kept = await store.rememberedFont(user, id).catch(() => undefined);
		if (kept) return kept;
		const bytes = await ok<ArrayBuffer>(
			api.GET('/api/v1/fonts/{id}/file', {
				params: { path: { id } },
				parseAs: 'arrayBuffer'
			}) as Promise<{ data?: ArrayBuffer; error?: unknown; response: Response }>
		);
		await store.rememberFont(user, id, bytes).catch(() => undefined);
		return bytes;
	}

	/** Adds a font and gives back its id, or null and says why not. */
	async add(file: File): Promise<string | null> {
		this.problem = '';
		if (file.size > MOST_BYTES) {
			this.problem = 'A font file can be 5 MB at most.';
			return null;
		}
		this.busy = true;
		try {
			const query = new URLSearchParams({ name: nameOf(file.name) });
			const made = await upload<Font>(`/api/v1/fonts?${query}`, file);
			await this.load();
			return made.id;
		} catch (error) {
			this.problem = messageOf(error);
			return null;
		} finally {
			this.busy = false;
		}
	}

	async remove(id: string): Promise<void> {
		this.problem = '';
		try {
			await ok(api.DELETE('/api/v1/fonts/{id}', { params: { path: { id } } }));
			await this.load();
		} catch (error) {
			this.problem = messageOf(error);
		}
	}
}

export const fonts = new Fonts();
