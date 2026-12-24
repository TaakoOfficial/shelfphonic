import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [libraries, system, lookup] = await Promise.all([
		ok(api.GET('/api/v1/libraries')),
		ok(api.GET('/api/v1/system')),
		ok(api.GET('/api/v1/metadata'))
	]);
	return { libraries, system, lookup };
}
