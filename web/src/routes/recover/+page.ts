import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const methods = await ok(api.GET('/api/v1/auth/methods'));
	return { available: methods.password_reset };
}
