/**
 * Keeps the app's own files, so that it opens without a connection, and answers for the books and
 * episodes a person has chosen to keep in the browser. Nothing else from the API is kept.
 */
import { version } from '$app/env';
import { assets, immutable } from '$app/manifest';
import { self } from '$app/service-worker';
import { answer, keyOf, keys, kept, listen } from '../lib/offline/store.ts';

const CACHE = `app-${version}`;
/** The page that every address of the app is answered with. */
const PAGE = '/';
/** The listed paths are relative to where this file is served from. */
const pathOf = (file: { path: string }) => new URL(file.path, location.href).pathname;
/** Named after their content, so a kept copy is never out of date. */
const hashed = new Set(immutable.map(pathOf));
/** The PDF reader's picture decoders are asked for by name, so no list has them. */
const decoders = ['/pdfjs/jbig2_nowasm_fallback.js', '/pdfjs/openjpeg_nowasm_fallback.js'];
const others = new Set([...assets.map(pathOf), ...decoders]);

self.addEventListener('install', (event) => {
	event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll([PAGE, ...hashed, ...others])));
});

self.addEventListener('activate', (event) => {
	event.waitUntil(
		caches
			.keys()
			.then((names) => Promise.all(names.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
			// So that the first visit can use what it keeps, without a reload.
			.then(() => self.clients.claim())
	);
});

/** The names something is kept under, or null until they have been read. */
let held: Set<string> | null = null;
const look = () =>
	keys().then(
		(found) => (held = found),
		() => (held = null)
	);
listen(() => void look());
void look();

/** A kept copy of what was asked for, or else whatever the server says. */
async function copy(request: Request, key: string): Promise<Response> {
	const found = await kept(key).catch(() => null);
	return found ? answer(found.blob, found.type, request.headers.get('range')) : fetch(request);
}

/** The network's answer, or the kept copy if the server can't be reached. */
async function fresh(request: Request, name: string): Promise<Response> {
	const saved = async () => (await caches.open(CACHE)).match(name);
	try {
		const response = await fetch(request);
		// A proxy in front answers like this when the server behind it is down.
		if ([502, 503, 504].includes(response.status)) return (await saved()) ?? response;
		return response;
	} catch (error) {
		const found = await saved();
		if (found) return found;
		throw error;
	}
}

self.addEventListener('fetch', (event) => {
	const { request } = event;
	const url = new URL(request.url);
	if (request.method !== 'GET' || url.origin !== location.origin) return;
	if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/opds')) {
		// Only what a page fetches, never an address opened by itself, and only when something is
		// kept under it: everything else goes to the server untouched.
		const key = request.mode === 'navigate' ? null : keyOf(url);
		if (key && (!held || held.has(key))) event.respondWith(copy(request, key));
		return;
	}
	if (hashed.has(url.pathname)) {
		event.respondWith(caches.match(url.pathname).then((found) => found ?? fetch(request)));
	} else if (others.has(url.pathname)) {
		event.respondWith(fresh(request, url.pathname));
	} else if (request.mode === 'navigate') {
		event.respondWith(fresh(request, PAGE));
	}
});
