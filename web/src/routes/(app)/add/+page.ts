import { redirect } from '@sveltejs/kit';
import { api, ok } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';

export async function load({ parent }) {
	await parent();
	if (!session.user?.can_add_books) redirect(307, '/');
	const [providers, destinations, downloads] = await Promise.all([
		ok(api.GET('/api/v1/content/providers')),
		ok(api.GET('/api/v1/content/destinations')),
		ok(api.GET('/api/v1/content/downloads'))
	]);
	return { providers, destinations, downloads };
}
