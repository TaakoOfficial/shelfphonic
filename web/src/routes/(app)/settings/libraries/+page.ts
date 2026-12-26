import { api, ok } from '#lib/api/client.ts';

export async function load({ parent }) {
	await parent();
	const [libraries, system, lookup, plugins] = await Promise.all([
		ok(api.GET('/api/v1/libraries')),
		ok(api.GET('/api/v1/system')),
		ok(api.GET('/api/v1/metadata')),
		ok(api.GET('/api/v1/plugins'))
	]);
	const storage = plugins.filter(
		(p) => p.status === 'on' && p.permissions.includes('storage.read')
	);
	return { libraries, system, lookup, storage };
}
