import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [plugins, libraries] = await Promise.all([
		ok(api.GET('/api/v1/plugins')),
		ok(api.GET('/api/v1/libraries'))
	]);
	return { plugins, libraries };
}
