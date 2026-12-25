import { api, ok } from '#lib/api/client.ts';
import { localDay } from '#lib/format.ts';

export async function load({ parent }) {
	await parent();
	const today = localDay(new Date());
	const [statistics, goals] = await Promise.all([
		ok(api.GET('/api/v1/statistics', { params: { query: { today } } })),
		ok(api.GET('/api/v1/goals'))
	]);
	return { today, statistics, goals };
}
