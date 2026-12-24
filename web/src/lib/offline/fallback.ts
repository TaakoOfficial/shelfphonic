/** What the pages show of a kept copy when the server can't be asked. */
import { session } from '#lib/session.svelte.ts';
import * as store from './store.ts';
import type { Item } from './store.ts';

async function finished(): Promise<Item[]> {
	if (!session.user) return [];
	try {
		return (await store.items(session.user.id)).filter((i) => i.state === 'done');
	} catch {
		return [];
	}
}

/**
 * A book with something of it kept here: the wanted edition if there is one, and the places
 * reached in every kept edition. `ids` are those editions.
 */
export async function keptWork(page: string, edition?: string, kind?: Item['kind']) {
	const of = (await finished()).filter((i) => i.page === page && (!kind || i.kind === kind));
	const first = of.find((i) => i.id === edition) ?? of[0];
	if (!first?.work) return null;
	const editions = first.work.editions.map(
		(e) => of.find((i) => i.id === e.id)?.work?.editions.find((own) => own.id === e.id) ?? e
	);
	return {
		work: { ...first.work, editions },
		book: of.find((i) => i.id === edition)?.book,
		ids: new Set(of.map((i) => i.id))
	};
}

/** The books with audio kept here, one entry each. */
export async function keptAudiobooks() {
	const books = (await finished()).flatMap((i) =>
		i.kind === 'audiobook' && i.work ? [i.work] : []
	);
	return [...new Map(books.map((work) => [work.id, work])).values()];
}

export async function keptEpisode(id: string) {
	return (await finished()).find((i) => i.id === id)?.episode;
}
