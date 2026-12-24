/**
 * Keeps the app's own files, so that it opens without a connection and can say what is wrong.
 * Nothing from the API is kept: books, covers and everything about a person stay on the server.
 */
import { version } from '$app/env';
import { assets, immutable } from '$app/manifest';
import { self } from '$app/service-worker';

const CACHE = `app-${version}`;
/** The page that every address of the app is answered with. */
const PAGE = '/';
/** The listed paths are relative to where this file is served from. */
const pathOf = (file: { path: string }) => new URL(file.path, location.href).pathname;
/** Named after their content, so a kept copy is never out of date. */
const hashed = new Set(immutable.map(pathOf));
const others = new Set(assets.map(pathOf));

self.addEventListener('install', (event) => {
	event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll([PAGE, ...hashed, ...others])));
});

self.addEventListener('activate', (event) => {
	event.waitUntil(
		caches
			.keys()
			.then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
	);
});

/** The network's answer, or the kept copy if the server can't be reached. */
async function fresh(request: Request, kept: string): Promise<Response> {
	const copy = async () => (await caches.open(CACHE)).match(kept);
	try {
		const response = await fetch(request);
		// A proxy in front answers like this when the server behind it is down.
		if ([502, 503, 504].includes(response.status)) return (await copy()) ?? response;
		return response;
	} catch (error) {
		const found = await copy();
		if (found) return found;
		throw error;
	}
}

self.addEventListener('fetch', (event) => {
	const { request } = event;
	const url = new URL(request.url);
	if (request.method !== 'GET' || url.origin !== location.origin) return;
	// Downloads and media go to the server untouched.
	if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/opds')) return;
	if (hashed.has(url.pathname)) {
		event.respondWith(caches.match(url.pathname).then((found) => found ?? fetch(request)));
	} else if (others.has(url.pathname)) {
		event.respondWith(fresh(request, url.pathname));
	} else if (request.mode === 'navigate') {
		event.respondWith(fresh(request, PAGE));
	}
});
