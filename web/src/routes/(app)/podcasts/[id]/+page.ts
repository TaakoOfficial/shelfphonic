import { api, ok } from '#lib/api/client.ts';

export async function load({ params, parent, url }) {
	await parent();
	const page = Math.max(Math.trunc(Number(url.searchParams.get('page'))) || 0, 0);
	const path = { id: params.id };
	const found = await ok(api.GET('/api/v1/podcasts/{id}', { params: { path, query: { page } } }));
	return { ...found, page };
}
