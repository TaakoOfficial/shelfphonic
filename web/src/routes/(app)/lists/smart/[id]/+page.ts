import { api, ok } from '#lib/api/client.ts';

export async function load({ params, url, parent }) {
	await parent();
	const path = { id: params.id };
	const page = Number(url.searchParams.get('page')) || 1;
	const [smart, works] = await Promise.all([
		ok(api.GET('/api/v1/smart-collections/{id}', { params: { path } })),
		ok(api.GET('/api/v1/smart-collections/{id}/works', { params: { path, query: { page } } }))
	]);
	return { smart, works };
}
