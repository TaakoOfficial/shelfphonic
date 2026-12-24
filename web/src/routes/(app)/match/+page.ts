import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	const { libraries } = await parent();
	const status = await ok(api.GET('/api/v1/matching'));
	return { libraries, status };
}
