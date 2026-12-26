import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	return { backup: await ok(api.GET('/api/v1/backup-destination')) };
}
