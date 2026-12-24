import { api, ok, unreachable } from '#lib/api/client.ts';
import { keptWork } from '#lib/offline/fallback.ts';

export async function load({ params, parent }) {
	await parent();
	const path = { id: params.id };
	try {
		return { work: await ok(api.GET('/api/v1/works/{id}', { params: { path } })) };
	} catch (error) {
		const kept = unreachable(error) && (await keptWork(params.id));
		if (!kept) throw error;
		return { work: kept.work };
	}
}
