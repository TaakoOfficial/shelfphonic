import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [providers, destinations, libraries] = await Promise.all([
		ok(api.GET('/api/v1/content/providers')),
		ok(api.GET('/api/v1/content/destinations')),
		ok(api.GET('/api/v1/libraries'))
	]);
	return { providers, destinations, libraries };
}
