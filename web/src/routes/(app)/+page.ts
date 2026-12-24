import { api, ok } from '#lib/api/client.ts';

type Filter = { library?: string; kind?: 'audiobook' | 'ebook' };

export async function load({ parent }) {
	const { libraries } = await parent();
	const newest = (filter: Filter = {}) =>
		ok(
			api.GET('/api/v1/works', {
				params: { query: { ...filter, sort: 'added', order: 'desc', page_size: 18 } }
			})
		);
	const [episodes, started, all, audiobooks, ebooks, ...each] = await Promise.all([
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
		episodes,
		started: started.items,
		all,
		audiobooks: audiobooks.total,
		ebooks: ebooks.total,
		rows
	};
}
