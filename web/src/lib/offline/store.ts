/**
 * What is kept in the browser for use without a connection. The pages write it and the service
 * worker reads it, so nothing here may need a page. See docs/decisions/0017-offline-copies.md.
 *
 * Everything belongs to the one account named in `meta`. Another account signing in, or signing
 * out, empties the lot.
 */
import type { components } from '../api/schema.d.ts';

type Schemas = components['schemas'];

export interface Item {
	/** The edition or episode. */
	id: string;
	/** The account that kept it. */
	owner: string;
	kind: 'audiobook' | 'ebook' | 'episode';
	/** The book or podcast it belongs to. */
	page: string;
	title: string;
	by: string;
	added: number;
	state: 'downloading' | 'paused' | 'failed' | 'done';
	/** Why it stopped, in words for a person. */
	error?: string;
	/** Stopped for want of a connection: carries on by itself when there is one. */
	waiting?: boolean;
	/** Bytes here, and in all if that is known. */
	got: number;
	size: number | null;
	/** Parts here, and in all. */
	done: number;
	parts: number;
	/** What the pages showing it need, as the server last said it. */
	work?: Schemas['WorkDetail'];
	book?: Schemas['Book'];
	/** An ebook's highlights and notes, as last seen, for use without a connection. */
	annotations?: Schemas['Annotation'][];
	/** An audiobook's bookmarks, likewise. */
	bookmarks?: Schemas['Bookmark'][];
	episode?: Schemas['EpisodeDetail'];
}

/** One address the app asks for, and what has been fetched of it. */
export interface Part {
	item: string;
	key: string;
	/** Where it is fetched from. */
	from: string;
	got: number;
	size: number | null;
	done: boolean;
	type: string;
	etag: string | null;
	/** Pictures and stylesheets may be missing from a book without spoiling it. */
	optional: boolean;
}

export interface Owner {
	id: string;
	user: Schemas['Me'];
}

/** Something that was removed without being asked for, to be told about. */
export interface Removed {
	title: string;
	why: string;
}

const NAME = 'shelfphonic-kept';
const STORES = ['meta', 'items', 'parts', 'chunks'] as const;
type Store = (typeof STORES)[number];

/** Nothing kept may run or load anything, whatever it claims to be. */
export const SEALED =
	"sandbox; default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";

let opened: Promise<IDBDatabase> | undefined;

function open(): Promise<IDBDatabase> {
	opened ??= new Promise<IDBDatabase>((resolve, reject) => {
		const request = indexedDB.open(NAME, 1);
		request.onupgradeneeded = () => {
			const db = request.result;
			db.createObjectStore('meta');
			db.createObjectStore('items', { keyPath: 'id' });
			db.createObjectStore('parts', { keyPath: ['item', 'key'] }).createIndex('key', 'key');
			db.createObjectStore('chunks', { keyPath: ['item', 'key', 'start'] });
		};
		request.onsuccess = () => {
			const db = request.result;
			// The browser may close it, when it clears the site's data for instance.
			db.onclose = () => (opened = undefined);
			db.onversionchange = () => {
				db.close();
				opened = undefined;
			};
			resolve(db);
		};
		request.onerror = () => reject(request.error ?? new Error('storage is unavailable'));
	}).catch((error: unknown) => {
		opened = undefined;
		throw error;
	});
	return opened;
}

function done<T>(request: IDBRequest<T>): Promise<T> {
	return new Promise((resolve, reject) => {
		request.onsuccess = () => resolve(request.result);
		request.onerror = () => reject(request.error ?? new Error('storage failed'));
	});
}

/** Runs `work` in one transaction. It may only wait for requests to the same database. */
async function within<T>(
	mode: IDBTransactionMode,
	stores: readonly Store[],
	work: (store: (name: Store) => IDBObjectStore) => Promise<T>
): Promise<T> {
	const db = await open();
	const transaction = db.transaction([...stores], mode);
	const finished = new Promise<void>((resolve, reject) => {
		transaction.oncomplete = () => resolve();
		// A full disk shows up here, as a `QuotaExceededError`.
		transaction.onabort = () => reject(transaction.error ?? new Error('storage failed'));
	});
	let result: T;
	try {
		result = await work((name) => transaction.objectStore(name));
	} catch (error) {
		finished.catch(() => undefined);
		try {
			transaction.abort();
		} catch {
			/* it has already ended */
		}
		throw transaction.error ?? error;
	}
	await finished;
	return result;
}

/** Every record of one item, or of one of its parts, in a store keyed by those. */
const under = (...key: string[]) => IDBKeyRange.bound(key, [...key, []]);

export const owner = () =>
	within(
		'readonly',
		['meta'],
		(store) => done(store('meta').get('owner')) as Promise<Owner | undefined>
	);

/** Takes the store over for an account. True if another one's copies had to be removed. */
export const claim = (user: Schemas['Me']) =>
	within('readwrite', STORES, async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		const other = Boolean(held && held.id !== user.id);
		if (other) await Promise.all(STORES.map((name) => done(store(name).clear())));
		await done(store('meta').put({ id: user.id, user } satisfies Owner, 'owner'));
		return other;
	});

export const wipe = () =>
	within('readwrite', STORES, async (store) => {
		await Promise.all(STORES.map((name) => done(store(name).clear())));
	});

export const items = (user: string) =>
	within('readonly', ['items'], async (store) =>
		((await done(store('items').getAll())) as Item[])
			.filter((item) => item.owner === user)
			.sort((a, b) => b.added - a.added)
	);

export const item = (id: string) =>
	within(
		'readonly',
		['items'],
		(store) => done(store('items').get(id)) as Promise<Item | undefined>
	);

export const parts = (id: string) =>
	within(
		'readonly',
		['parts'],
		(store) => done(store('parts').getAll(under(id))) as Promise<Part[]>
	);

/**
 * Changes an item if it is still there and still its owner's: not removed, and nobody else
 * signed in since. Everything written for a download goes through here, so that nothing can be
 * added after it has been taken away.
 */
export async function change(
	id: string,
	edit: (item: Item, store: (name: Store) => IDBObjectStore) => Promise<void> | void
): Promise<Item | null> {
	return within('readwrite', STORES, async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		const found = (await done(store('items').get(id))) as Item | undefined;
		if (!found || found.owner !== held?.id) return null;
		await edit(found, store);
		await done(store('items').put(found));
		return found;
	});
}

/** Adds a new item, for the account that owns the store. */
export const add = (item: Item) =>
	within('readwrite', ['meta', 'items'], async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		if (held?.id !== item.owner) return false;
		await done(store('items').put(item));
		return true;
	});

/** Adds the parts that are not there yet, and counts them. */
export const plan = (id: string, wanted: Part[]) =>
	change(id, async (item, store) => {
		for (const part of wanted) {
			const known = await done(store('parts').getKey([id, part.key]));
			if (known === undefined) await done(store('parts').put(part));
		}
		item.parts = await done(store('parts').count(under(id)));
	});

/** Keeps the next piece of a part. */
export const append = (part: Part, blob: Blob) =>
	change(part.item, async (item, store) => {
		if (blob.size > 0) {
			await done(
				store('chunks').put({ item: part.item, key: part.key, start: part.got - blob.size, blob })
			);
		}
		await done(store('parts').put(part));
		item.got += blob.size;
	});

/** Throws away what there is of a part, to fetch it again from the start. */
export const restart = (part: Part) =>
	change(part.item, async (item, store) => {
		item.got -= part.got;
		if (part.done) item.done -= 1;
		part.got = 0;
		part.done = false;
		await done(store('chunks').delete(under(part.item, part.key)));
		await done(store('parts').put(part));
	});

export const complete = (part: Part) =>
	change(part.item, async (item, store) => {
		part.done = true;
		part.size = part.got;
		await done(store('parts').put(part));
		item.done += 1;
	});

/** Leaves out a part the server does not have. */
export const drop = (part: Part) =>
	change(part.item, async (item, store) => {
		item.got -= part.got;
		item.parts -= 1;
		await done(store('chunks').delete(under(part.item, part.key)));
		await done(store('parts').delete([part.item, part.key]));
	});

export const remove = (id: string) =>
	within('readwrite', ['items', 'parts', 'chunks'], async (store) => {
		await done(store('chunks').delete(under(id)));
		await done(store('parts').delete(under(id)));
		await done(store('items').delete(id));
	});

/** False if the browser has dropped some of a finished copy. */
export const intact = (id: string) =>
	within('readonly', ['parts', 'chunks'], async (store) => {
		const found = (await done(store('parts').getAll(under(id)))) as Part[];
		for (const part of found) {
			const chunks = (await done(store('chunks').getAll(under(id, part.key)))) as {
				blob: Blob;
			}[];
			if (part.done && chunks.reduce((sum, c) => sum + c.blob.size, 0) !== part.size) return false;
		}
		return found.length > 0;
	});

export const notices = () =>
	within(
		'readonly',
		['meta'],
		async (store) => ((await done(store('meta').get('notices'))) as Removed[] | undefined) ?? []
	);

export const setNotices = (list: Removed[]) =>
	within('readwrite', ['meta'], async (store) => {
		await done(store('meta').put(list.slice(-50), 'notices'));
	});

/** Adds notices for an account, unless the store has passed to another one. */
export const addNotices = (user: string, added: Removed[]) =>
	within('readwrite', ['meta'], async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		if (held?.id !== user) return;
		const list = ((await done(store('meta').get('notices'))) as Removed[] | undefined) ?? [];
		await done(store('meta').put([...list, ...added].slice(-50), 'notices'));
	});

/** Tells other tabs, and the service worker, that what is kept has changed. */
export function announce() {
	const channel = new BroadcastChannel(NAME);
	channel.postMessage('changed');
	channel.close();
}

export function listen(changed: () => void) {
	new BroadcastChannel(NAME).onmessage = changed;
}

export type Place = { progress: Schemas['Progress'] } | { reading: Schemas['ReadingProgress'] };

/** Notes where someone got to, so that the copy opens there without a connection. */
export const remember = (user: string, id: string, place: Place) =>
	change(id, (item) => {
		// Another account may have kept the same book since this tab's user signed in.
		if (item.owner !== user) return;
		const edition = item.work?.editions.find((e) => e.id === id);
		if (edition) Object.assign(edition, place);
		if (item.episode && 'progress' in place) item.episode.episode.progress = place.progress;
	});

/** Keeps the latest highlights and notes with a copy of an ebook. */
export const rememberAnnotations = (user: string, id: string, annotations: Item['annotations']) =>
	change(id, (item) => {
		if (item.owner === user) item.annotations = annotations;
	});

/** Keeps the latest bookmarks with a copy of an audiobook. */
export const rememberBookmarks = (user: string, id: string, bookmarks: Item['bookmarks']) =>
	change(id, (item) => {
		if (item.owner === user) item.bookmarks = bookmarks;
	});

/*
 * The account's own reading fonts, as last seen. They sit beside the books, so signing out or
 * another account signing in removes them with everything else.
 */
async function ownMeta<T>(
	user: string,
	mode: IDBTransactionMode,
	work: (meta: IDBObjectStore) => Promise<T>
): Promise<T | undefined> {
	return within(mode, ['meta'], async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		return held?.id === user ? work(store('meta')) : undefined;
	});
}

/** Keeps the list of fonts, and lets go of the files of those no longer in it. */
export const rememberFonts = (user: string, list: Schemas['Font'][]) =>
	ownMeta(user, 'readwrite', async (meta) => {
		await done(meta.put(list, 'fonts'));
		const wanted = new Set<IDBValidKey>(list.map((font) => `font:${font.id}`));
		for (const key of await done(meta.getAllKeys())) {
			if (String(key).startsWith('font:') && !wanted.has(key)) await done(meta.delete(key));
		}
	});

export const rememberedFonts = async (user: string) =>
	((await ownMeta(user, 'readonly', (meta) => done(meta.get('fonts')))) as
		Schemas['Font'][] | undefined) ?? [];

export const rememberFont = (user: string, id: string, bytes: ArrayBuffer) =>
	ownMeta(user, 'readwrite', async (meta) => {
		await done(meta.put(bytes, `font:${id}`));
	});

export const rememberedFont = (user: string, id: string) =>
	ownMeta(user, 'readonly', (meta) => done(meta.get(`font:${id}`))) as Promise<
		ArrayBuffer | undefined
	>;

/** The name a kept answer is filed under, or null for an address that is never kept. */
export function keyOf(url: URL): string | null {
	const path = url.pathname;
	if (/^\/api\/v1\/(files|episodes)\/[^/]+\/stream$/.test(path)) return path;
	if (/^\/api\/v1\/editions\/[^/]+\/book\/(file|pages\/\d+)$/.test(path)) return path;
	if (/^\/api\/v1\/editions\/[^/]+\/book\/resource$/.test(path)) {
		const inside = url.searchParams.get('path');
		return inside === null ? null : `${path}?path=${encodeURIComponent(inside)}`;
	}
	// A cover's version is part of its name, so a new one is never hidden by an old one.
	if (/^\/api\/v1\/(works|podcasts)\/[^/]+\/cover$/.test(path)) {
		return `${path}?v=${encodeURIComponent(url.searchParams.get('v') ?? '')}`;
	}
	return null;
}

/** Every name that something is kept under, ready or not. */
export const keys = () =>
	within(
		'readonly',
		['parts'],
		async (store) =>
			new Set(
				((await done(store('parts').index('key').getAllKeys())) as [string, string][]).map(
					([, key]) => key
				)
			)
	);

/** A finished copy of what is filed under a name, belonging to whoever is signed in. */
export const kept = (key: string) =>
	within('readonly', STORES, async (store) => {
		const held = (await done(store('meta').get('owner'))) as Owner | undefined;
		if (!held) return null;
		const found = (await done(store('parts').index('key').getAll(key))) as Part[];
		for (const part of found) {
			if (!part.done) continue;
			const item = (await done(store('items').get(part.item))) as Item | undefined;
			if (item?.owner !== held.id) continue;
			const chunks = (await done(store('chunks').getAll(under(part.item, part.key)))) as {
				blob: Blob;
			}[];
			const blob = new Blob(chunks.map((c) => c.blob));
			// Less than was written means the browser has dropped some of it.
			if (blob.size !== part.size) continue;
			return { blob, type: part.type };
		}
		return null;
	});

export type Range = { start: number; end: number } | 'whole' | 'unsatisfiable';

/** Reads a single-range `Range` header, as the server does. `end` is not included. */
export function parseRange(header: string | null, size: number): Range {
	const found = /^bytes=(\d*)-(\d*)$/.exec(header?.trim() ?? '');
	if (!found) return 'whole';
	const [, first, last] = found;
	let start: number;
	let end = size;
	if (first) {
		start = Number(first);
		if (last) {
			if (Number(last) < start) return 'whole';
			end = Math.min(Number(last) + 1, size);
		}
	} else if (last) {
		if (Number(last) === 0) return 'unsatisfiable';
		start = Math.max(size - Number(last), 0);
	} else return 'whole';
	return start >= size ? 'unsatisfiable' : { start, end };
}

/** Types that are safe to hand back. Anything else is only bytes. */
const SAFE =
	/^(audio\/[\w.+-]+|image\/(jpeg|png|gif|webp|avif|bmp)|application\/pdf|text\/plain)(;|$)/;

/** A kept copy as an answer to a request, with byte ranges. */
export function answer(blob: Blob, type: string, range: string | null): Response {
	const headers: Record<string, string> = {
		'content-type': SAFE.test(type) ? type : 'application/octet-stream',
		'content-security-policy': SEALED,
		'x-content-type-options': 'nosniff',
		'cache-control': 'no-store',
		'accept-ranges': 'bytes'
	};
	const wanted = parseRange(range, blob.size);
	if (wanted === 'unsatisfiable') {
		headers['content-range'] = `bytes */${blob.size}`;
		return new Response(null, { status: 416, headers });
	}
	const { start, end } = wanted === 'whole' ? { start: 0, end: blob.size } : wanted;
	headers['content-length'] = String(end - start);
	if (wanted !== 'whole') headers['content-range'] = `bytes ${start}-${end - 1}/${blob.size}`;
	return new Response(blob.slice(start, end), {
		status: wanted === 'whole' ? 200 : 206,
		headers
	});
}
