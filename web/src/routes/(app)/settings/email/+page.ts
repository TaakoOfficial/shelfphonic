import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [email, signIn, readers, sends] = await Promise.all([
		ok(api.GET('/api/v1/auth/email')),
		ok(api.GET('/api/v1/auth/sign-in')),
		ok(api.GET('/api/v1/ereaders')),
		ok(api.GET('/api/v1/ereaders/sends'))
	]);
	return { email, signIn, readers, sends };
}
