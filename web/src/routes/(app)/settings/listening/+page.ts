import { api, ok } from '#lib/api/client.ts';

export async function load({ parent, url }) {
	await parent();
	const page = Math.max(0, Math.floor(Number(url.searchParams.get('page')) || 0));
	const history = await ok(api.GET('/api/v1/listening', { params: { query: { page } } }));
	return { history, page };
}
