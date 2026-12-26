import { api, ok, unreachable } from '#lib/api/client.ts';
import { sync } from '#lib/offline/sync.svelte.ts';
import type { operations } from '#lib/api/schema.d.ts';

export const PER_PAGE = 50;

type Query = NonNullable<operations['annotations_everything']['parameters']['query']>;

export async function load({ url, parent }) {
	await parent();
	const q = url.searchParams.get('q') ?? '';
	const show = (url.searchParams.get('show') || undefined) as Query['show'];
	const colour = (url.searchParams.get('colour') || undefined) as Query['colour'];
	const page = Math.max(1, Math.trunc(Number(url.searchParams.get('page')) || 1));
	const query = { q, show, colour, offset: (page - 1) * PER_PAGE, limit: PER_PAGE };
	// What waits to be sent is part of the list.
	await sync.flush();
	try {
		const found = await ok(api.GET('/api/v1/annotations', { params: { query } }));
		return { found, q, show, colour, page };
	} catch (error) {
		if (!unreachable(error)) throw error;
		return { found: null, q, show, colour, page };
	}
}
