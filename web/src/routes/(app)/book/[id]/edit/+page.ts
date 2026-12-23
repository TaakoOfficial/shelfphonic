import { api, ok } from '#lib/api/client.ts';

export async function load({ params, parent }) {
	await parent();
	const path = { id: params.id };
	return { work: await ok(api.GET('/api/v1/works/{id}', { params: { path } })) };
}
