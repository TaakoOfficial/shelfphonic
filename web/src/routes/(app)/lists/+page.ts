import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [lists, smart] = await Promise.all([
		ok(api.GET('/api/v1/lists')),
		ok(api.GET('/api/v1/smart-collections'))
	]);
	return { lists, smart };
}
