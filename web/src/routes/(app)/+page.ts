import { api, ok } from '#lib/api/client.ts';
import type { SectionId } from '#lib/home.ts';

type Filter = { library?: string; kind?: 'audiobook' | 'ebook' };

export async function load({ parent }) {
	const { libraries } = await parent();
	const newest = (filter: Filter = {}) =>
		ok(
			api.GET('/api/v1/works', {
				params: { query: { ...filter, sort: 'added', order: 'desc', page_size: 18 } }
			})
		);
	const layout = await ok(api.GET('/api/v1/home/layout'));
	const shown = new Set(layout.sections.filter((s) => !s.hidden).map((s) => s.id));
	// What a hidden section would show is not asked for.
	const when = <T>(id: SectionId, ask: () => Promise<T>, otherwise: T) =>
		shown.has(id) ? ask() : Promise.resolve(otherwise);
	const extras = Promise.all([
		when('next_in_series', () => ok(api.GET('/api/v1/home/next-in-series')), []),
		when('recommended', () => ok(api.GET('/api/v1/home/recommendations')), []),
		// Also decides whether there is anything at all to show.
		ok(api.GET('/api/v1/home/new-episodes')),
		when('favourites', () => ok(api.GET('/api/v1/home/favourites')), {
			authors: [],
			narrators: []
		}),
		when(
			'lists',
			() => ok(api.GET('/api/v1/lists', { params: { query: { kind: 'playlist' } } })),
			[]
		),
		when('lists', () => ok(api.GET('/api/v1/smart-collections')), [])
	]);
	const books = Promise.all([
		ok(api.GET('/api/v1/podcasts/continue')),
		ok(
			api.GET('/api/v1/works', {
				params: {
					query: {
						progress: 'started',
						available: true,
						sort: 'listened',
						order: 'desc',
						page_size: 18
					}
				}
			})
		),
		newest(),
		newest({ kind: 'audiobook' }),
		newest({ kind: 'ebook' }),
		...(libraries.length > 1 ? libraries.map((l) => newest({ library: l.id })) : [])
	]);
	const [
		[nextInSeries, recommended, newEpisodes, favourites, playlists, smart],
		[episodes, started, all, audiobooks, ebooks, ...each]
	] = await Promise.all([extras, books]);
	// Rows that would only repeat "Recently added" are left out.
	const rows =
		libraries.length > 1
			? libraries.map((l, i) => ({
					name: `New in ${l.name}`,
					href: `/library?library=${l.id}&sort=added&order=desc`,
					page: each[i]
				}))
			: audiobooks.total > 0 && ebooks.total > 0
				? [
						{ name: 'Audiobooks', href: '/library?kind=audiobook', page: audiobooks },
						{ name: 'Ebooks', href: '/library?kind=ebook', page: ebooks }
					]
				: [];
	return {
		sections: layout.sections,
		nextInSeries,
		// A book is not suggested twice on one page.
		recommended: recommended.filter(
			(r) => !nextInSeries.some((next) => next.work.id === r.work.id)
		),
		newEpisodes,
		favourites,
		playlists,
		smart: smart.filter((s) => !s.shared),
		episodes,
		started: started.items,
		all,
		audiobooks: audiobooks.total,
		ebooks: ebooks.total,
		rows
	};
}
