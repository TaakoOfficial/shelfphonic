import { api, ok } from '#lib/api/client.ts';
import { session } from '#lib/session.svelte.ts';

export async function load({ parent, url }) {
	await parent();
	const number = (key: string) => Math.max(0, Math.trunc(Number(url.searchParams.get(key))) || 0);
	const openPage = number('waiting');
	const answeredPage = number('answered');
	const list = (open: boolean, page: number) =>
		ok(api.GET('/api/v1/requests', { params: { query: { open, page } } }));
	const [open, answered, providers] = await Promise.all([
		list(true, openPage),
		list(false, answeredPage),
		// Administrators can look for a request in the sources that are on.
		session.user?.role === 'admin' ? ok(api.GET('/api/v1/content/providers')) : []
	]);
	return { open, answered, openPage, answeredPage, providers };
}
