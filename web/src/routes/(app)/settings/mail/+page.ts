import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [mail, returned] = await Promise.all([
		ok(api.GET('/api/v1/email')),
		ok(api.GET('/api/v1/email/bounces'))
	]);
	return { mail, returned };
}
