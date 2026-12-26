import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	const { libraries } = await parent();
	const [status, plugins] = await Promise.all([
		ok(api.GET('/api/v1/matching')),
		ok(api.GET('/api/v1/metadata/plugins'))
	]);
	return { libraries, status, plugins: plugins.filter((p) => p.many) };
}
