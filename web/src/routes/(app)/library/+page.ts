import { api, ok } from '#lib/api/client.ts';
import type { operations } from '#lib/api/schema.d.ts';

type Query = NonNullable<operations['books_list']['parameters']['query']>;

const SORTS = ['title', 'author', 'added', 'year', 'sequence', 'relevance'] as const;

export async function load({ url, parent }) {
	const { libraries } = await parent();
	const get = (key: string) => url.searchParams.get(key) || undefined;
	const kind = get('kind');
	const series = get('series');
	const q = get('q');
	const query: Query = {
		q,
		series,
		library: get('library'),
		author: get('author'),
		narrator: get('narrator'),
		genre: get('genre'),
		kind: kind === 'audiobook' || kind === 'ebook' ? kind : undefined,
		available: get('missing') ? false : undefined,
		sort: SORTS.find((s) => s === get('sort')) ?? (series ? 'sequence' : undefined),
		order: get('order') === 'desc' ? 'desc' : undefined,
		page: Number(get('page')) || 1
	};
	// Names for whatever the list is narrowed to.
	const nameIn = async (
		id: string | null | undefined,
		list: () => Promise<{ id: string; name: string }[]>
	) => (id ? (await list()).find((entry) => entry.id === id)?.name : undefined);
	const [works, ...headings] = await Promise.all([
		ok(api.GET('/api/v1/works', { params: { query } })),
		nameIn(query.author, () => ok(api.GET('/api/v1/authors'))),
		nameIn(series, () => ok(api.GET('/api/v1/series'))),
		nameIn(query.genre, () => ok(api.GET('/api/v1/genres'))),
		nameIn(query.narrator, () => ok(api.GET('/api/v1/narrators')))
	]);
	const [author, seriesName, genre, narrator] = headings;
	const heading =
		seriesName ??
		author ??
		genre ??
		(narrator && `Narrated by ${narrator}`) ??
		(query.available === false ? 'Books with missing files' : undefined) ??
		(q ? `Results for “${q}”` : 'Library');
	return { libraries, works, query, heading };
}
