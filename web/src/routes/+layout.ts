import { redirect } from '@sveltejs/kit';
import { api, ApiError, ok } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';

export const ssr = false;

export async function load({ url }) {
	await session.start();
	const open = url.pathname === '/login' || url.pathname === '/setup';
	if (session.user) {
		if (open) redirect(307, '/');
		return;
	}
	let needs_setup;
	try {
		({ needs_setup } = await ok(api.GET('/api/v1/setup')));
	} catch (error) {
		// No connection, or a proxy answering for a server that is down. Not a sign-out.
		if (error instanceof ApiError && [0, 502, 503, 504].includes(error.status)) {
			if (!(await session.resumeOffline())) return { unreachable: true };
			// What can be used without a connection: the kept copies, their books and the queue.
			if (!['/downloads', '/queue'].includes(url.pathname) && !url.pathname.startsWith('/book/')) {
				redirect(307, '/downloads');
			}
			return;
		}
		throw error;
	}
	if (needs_setup) {
		if (url.pathname !== '/setup') redirect(307, '/setup');
	} else if (url.pathname !== '/login') {
		const target = url.pathname + url.search;
		redirect(307, target === '/' ? '/login' : `/login?next=${encodeURIComponent(target)}`);
	}
}
