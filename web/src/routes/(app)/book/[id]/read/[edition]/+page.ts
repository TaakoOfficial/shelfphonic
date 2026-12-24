import { error } from '@sveltejs/kit';
import { api, ok } from '#lib/api/client.ts';
import { outbox } from '#lib/outbox.ts';

export async function load({ params, parent }) {
	await parent();
	const path = { id: params.edition };
	const [work, book, saved] = await Promise.all([
		ok(api.GET('/api/v1/works/{id}', { params: { path: { id: params.id } } })),
		ok(api.GET('/api/v1/editions/{id}/book', { params: { path } })),
		ok(api.GET('/api/v1/editions/{id}/reading', { params: { path } }))
	]);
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
		known: saved?.updated_at ?? 0
	};
}
