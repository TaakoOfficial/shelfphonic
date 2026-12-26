import { error } from '@sveltejs/kit';
import { api, ok, unreachable } from '#lib/api/client.ts';
import { keptWork } from '#lib/offline/fallback.ts';
import { outbox } from '#lib/outbox.ts';

export async function load({ params, parent, url }) {
	await parent();
	const path = { id: params.edition };
	/** What the server says, or what was kept with the copy when it can't be asked. */
	async function facts() {
		try {
			return await Promise.all([
				ok(api.GET('/api/v1/works/{id}', { params: { path: { id: params.id } } })),
				ok(api.GET('/api/v1/editions/{id}/book', { params: { path } })),
				ok(api.GET('/api/v1/editions/{id}/reading', { params: { path } }))
			]);
		} catch (error) {
			const kept = unreachable(error) && (await keptWork(params.id, params.edition));
			if (!kept || !kept.book) throw error;
			const edition = kept.work.editions.find((e) => e.id === params.edition);
			return [kept.work, kept.book, edition?.reading ?? null] as const;
		}
	}
	const [work, book, saved] = await facts();
	if (!work.editions.some((e) => e.id === params.edition)) {
		error(404, 'That book has no such edition.');
	}
	// A place this device has not managed to send yet is newer than the server's.
	const place = outbox.unsentPlace(params.edition) ?? saved;
	return {
		work,
		book,
		edition: params.edition,
		// A finished book opens at its beginning again.
		start: place && !place.finished ? place.location : undefined,
		known: saved?.updated_at ?? 0,
		mark: url.searchParams.get('mark')
	};
}
