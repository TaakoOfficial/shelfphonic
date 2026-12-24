import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [passwords, account] = await Promise.all([
		ok(api.GET('/api/v1/auth/app-passwords')),
		ok(api.GET('/api/v1/auth/sign-in'))
	]);
	return { passwords, account };
}
