import { api, ok } from '#lib/api/client.ts';

export async function load() {
	return { status: await ok(api.GET('/api/v1/setup')) };
}
