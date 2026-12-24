import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [keys, account, twoFactor] = await Promise.all([
		ok(api.GET('/api/v1/auth/api-keys')),
		ok(api.GET('/api/v1/auth/sign-in')),
		ok(api.GET('/api/v1/auth/two-factor'))
	]);
	return { keys, account, twoFactor };
}
