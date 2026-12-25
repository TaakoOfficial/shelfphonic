import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [report, plan] = await Promise.all([
		ok(api.GET('/api/v1/dashboard')),
		ok(api.GET('/api/v1/dashboard/limits'))
	]);
	return { report, plan };
}
