import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [sessions, twoFactor, account, email] = await Promise.all([
		ok(api.GET('/api/v1/auth/sessions')),
		ok(api.GET('/api/v1/auth/two-factor')),
		ok(api.GET('/api/v1/auth/sign-in')),
		ok(api.GET('/api/v1/auth/email'))
	]);
	return { sessions, twoFactor, account, email };
}
