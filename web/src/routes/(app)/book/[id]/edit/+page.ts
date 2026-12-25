import { api, ok } from '#lib/api/client.ts';

export async function load({ params, parent }) {
	await parent();
	const path = { id: params.id };
	const [work, lookup, sources] = await Promise.all([
		ok(api.GET('/api/v1/works/{id}', { params: { path } })),
		// Only for people who may edit; the page says so itself when they may not.
		ok(api.GET('/api/v1/metadata')).catch(() => ({ enabled: false })),
		ok(api.GET('/api/v1/metadata/plugins')).catch(() => [])
	]);
	return { work, lookup, sources };
}
