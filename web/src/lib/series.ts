/** Finds what follows a book in its series. */
import { api, ok, unreachable, type WorkDetail, type WorkSummary } from '#lib/api/client.ts';
import { keptAudiobooks, keptWork } from '#lib/offline/fallback.ts';

export interface UpNext {
	work: string;
	edition: string;
	title: string;
	series: string;
	/** The number it has in the series. */
	sequence: string;
}

/** The first and last number a place in a series covers: "2.5", or "1-3" for three in one. */
export function numbersOf(sequence: string | null | undefined): [number, number] | null {
	const found = /^\s*(\d+(?:\.\d+)?)(?:\s*-\s*(\d+(?:\.\d+)?))?/.exec(sequence ?? '');
	if (!found) return null;
	const first = Number(found[1]);
	return [first, Math.max(first, Number(found[2] ?? first))];
}

/**
 * The books that come after a place in a series, nearest first. Books without a number have no
 * known place, so none of them follows. With `adjacent`, only the very next number will do:
 * for when not every book of the series is known.
 */
export function following<T extends Pick<WorkSummary, 'id' | 'series'>>(
	books: T[],
	series: string,
	after: { work: string; sequence: string | null | undefined },
	adjacent = false
): { book: T; sequence: string }[] {
	const current = numbersOf(after.sequence);
	if (!current) return [];
	const last = current[1];
	return books
		.flatMap((book) => {
			const sequence = book.series.find((s) => s.id === series)?.sequence;
			const numbers = numbersOf(sequence);
			if (book.id === after.work || !sequence || !numbers) return [];
			const [first] = numbers;
			if (first <= last || (adjacent && first > last + 1)) return [];
			return [{ book, sequence, first }];
		})
		.sort((a, b) => a.first - b.first)
		.map(({ book, sequence }) => ({ book, sequence }));
}

/** Every audiobook of a series that this account can see. */
async function inSeries(series: string): Promise<WorkSummary[]> {
	const books: WorkSummary[] = [];
	for (let page = 1; ; page++) {
		const found = await ok(
			api.GET('/api/v1/works', {
				params: {
					query: {
						series,
						kind: 'audiobook',
						available: true,
						sort: 'sequence',
						page,
						page_size: 200
					}
				}
			})
		);
		books.push(...found.items);
		if (found.items.length === 0 || books.length >= found.total) return books;
	}
}

async function detail(id: string): Promise<WorkDetail | null> {
	try {
		return await ok(api.GET('/api/v1/works/{id}', { params: { path: { id } } }));
	} catch (error) {
		if (!unreachable(error)) throw error;
		const kept = await keptWork(id, undefined, 'audiobook');
		return kept && { ...kept.work, editions: kept.work.editions.filter((e) => kept.ids.has(e.id)) };
	}
}

/**
 * The next book of the current one's series that can be listened to, preferring the same
 * narrators. Without a connection only what is kept on this device counts, and only the very
 * next number, so that no book is passed over unnoticed.
 */
export async function nextInSeries(work: WorkDetail, narrators: string[]): Promise<UpNext | null> {
	for (const series of work.series) {
		let offline = false;
		const books = await inSeries(series.id).catch(async (error: unknown) => {
			if (!unreachable(error)) throw error;
			offline = true;
			return keptAudiobooks();
		});
		const after = { work: work.id, sequence: series.sequence };
		for (const { book, sequence } of following(books, series.id, after, offline)) {
			const found = await detail(book.id);
			const playable = found?.editions.filter(
				(e) =>
					e.kind === 'audiobook' && e.status === 'present' && e.files.some((f) => f.duration_ms)
			);
			const edition =
				playable?.find((e) => e.id === found?.progress?.edition_id) ??
				playable?.find((e) => e.narrators.some((n) => narrators.includes(n.id))) ??
				playable?.[0];
			if (edition) {
				return {
					work: book.id,
					edition: edition.id,
					title: found!.title,
					series: series.name,
					sequence
				};
			}
			// Kept copies are few: one that can't be played must not let a later one jump in.
			if (offline) break;
		}
	}
	return null;
}
