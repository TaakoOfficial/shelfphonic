import { redirect } from '@sveltejs/kit';
import { api, ok } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';

export const ssr = false;

export async function load({ url }) {
	await session.start();
	const open = url.pathname === '/login' || url.pathname === '/setup';
	if (session.user) {
		if (open) redirect(307, '/');
		return;
	}
	const { needs_setup } = await ok(api.GET('/api/v1/setup'));
	if (needs_setup) {
		if (url.pathname !== '/setup') redirect(307, '/setup');
	} else if (url.pathname !== '/login') {
		const target = url.pathname + url.search;
		redirect(307, target === '/' ? '/login' : `/login?next=${encodeURIComponent(target)}`);
	}
}
