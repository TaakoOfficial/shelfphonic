import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	return { passwords: await ok(api.GET('/api/v1/auth/app-passwords')) };
}
