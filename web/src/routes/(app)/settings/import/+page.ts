import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [users, libraries] = await Promise.all([
		ok(api.GET('/api/v1/users')),
		ok(api.GET('/api/v1/libraries'))
	]);
	return { users, libraries };
}
