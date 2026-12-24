/** Fetches one part into the browser, carrying on from where it stopped if it can. */
import { ApiError, toError } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';
import * as store from './store.ts';
import type { Item, Part } from './store.ts';

/** How much is gathered before it is written. No more than this is lost if the tab closes. */
const PIECE = 4 * 1024 * 1024;
/** How often what has arrived but not been written is shown. */
const SHOW_EVERY = 250;

/** The item was removed, or someone else signed in: stop without a word. */
export class Gone extends Error {}

/** The reason to abort with when the item is being removed, so that nothing more is written. */
export const REMOVED = 'removed';

async function ask(url: string, headers: Headers, signal: AbortSignal): Promise<Response> {
	const send = () => {
		if (session.token) headers.set('authorization', `Bearer ${session.token}`);
		return fetch(url, { headers, signal, cache: 'no-store' });
	};
	const response = await send();
	if (response.status !== 401 || !session.user) return response;
	return (await session.refresh()) ? send() : response;
}

/** The total length named by a `Content-Range` or `Content-Length` header. */
function length(response: Response): number | null {
	const range = response.headers.get('content-range');
	const text = range ? range.split('/')[1] : response.headers.get('content-length');
	// A compressed answer's length is not that of what arrives here.
	if (!range && response.headers.get('content-encoding')) return null;
	return text && /^\d+$/.test(text) ? Number(text) : null;
}

export async function fetchPart(
	part: Part,
	signal: AbortSignal,
	progress: (item: Item) => void
): Promise<void> {
	const headers = new Headers();
	if (part.got > 0) {
		headers.set('range', `bytes=${part.got}-`);
		if (part.etag) headers.set('if-range', part.etag);
	}
	const response = await ask(part.from, headers, signal);
	let latest = (await store.item(part.item)) ?? null;
	const check = (item: Item | null) => {
		if (!item) throw new Gone();
		latest = item;
		progress(item);
	};

	if (part.got > 0) {
		const carriesOn =
			response.status === 206 &&
			response.headers.get('content-range')?.startsWith(`bytes ${part.got}-`) &&
			// Something must say that this is the same file, or two could be spliced together.
			(part.size === null ? part.etag !== null : length(response) === part.size);
		if (!carriesOn) {
			check(await store.restart(part));
			// The server sent the whole thing, which will do. Anything else means asking again.
			if (response.status !== 200) {
				await response.body?.cancel();
				return fetchPart(part, signal, progress);
			}
		}
	}
	if (!response.ok) {
		if (part.optional && [404, 422].includes(response.status)) {
			check(await store.drop(part));
			return;
		}
		throw toError(await response.json().catch(() => undefined), response.status);
	}

	const total = length(response);
	part.size = total;
	part.etag = response.headers.get('etag');
	part.type = response.headers.get('content-type') ?? '';
	const reader = response.body!.getReader();
	let gathered: Uint8Array<ArrayBuffer>[] = [];
	let held = 0;
	const write = async () => {
		const blob = new Blob(gathered);
		gathered = [];
		held = 0;
		part.got += blob.size;
		check(await store.append(part, blob));
	};
	let shown = 0;
	try {
		for (;;) {
			const { done, value } = await reader.read();
			if (done) break;
			gathered.push(value);
			held += value.length;
			if (held >= PIECE) await write();
			else if (latest && Date.now() - shown > SHOW_EVERY) {
				shown = Date.now();
				progress({ ...latest, got: latest.got + held });
			}
		}
	} catch (error) {
		// Keeps what has arrived, so that resuming starts from there.
		if (held > 0 && !(error instanceof Gone) && signal.reason !== REMOVED) {
			await write().catch(() => undefined);
		}
		throw error;
	} finally {
		reader.cancel().catch(() => undefined);
	}
	await write();
	if (total !== null && part.got !== total) {
		throw new ApiError('The download was cut short. Resume to try again.', 'short', 0);
	}
	check(await store.complete(part));
}
