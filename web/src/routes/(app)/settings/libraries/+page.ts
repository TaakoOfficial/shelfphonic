import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [libraries, system] = await Promise.all([
		ok(api.GET('/api/v1/libraries')),
		ok(api.GET('/api/v1/system'))
	]);
	return { libraries, system };
}
