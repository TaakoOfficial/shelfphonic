import { api, ok, unreachable } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	try {
		return { libraries: await ok(api.GET('/api/v1/libraries')) };
	} catch (error) {
		// Without a connection the pages that work from what is kept must still open.
		if (!unreachable(error)) throw error;
		return { libraries: [] };
	}
}
