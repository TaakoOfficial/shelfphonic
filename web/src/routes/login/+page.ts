import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	// The password form works without this, so a failure only hides the other ways in.
	const methods = await ok(api.GET('/api/v1/auth/methods')).catch(() => null);
	return { methods };
}
