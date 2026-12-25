import { api, ok } from '#lib/api/client.ts';

export async function load({ params, parent }) {
	await parent();
	const path = { id: params.edition };
	return { view: await ok(api.GET('/api/v1/editions/{id}/audio', { params: { path } })) };
}
