/** Works out everything the players and readers will ask for, so that it can all be kept. */
import { api, ok, type WorkDetail } from '#lib/api/client.ts';
import { tracksOf } from '#lib/player.svelte.ts';
import { resolvePath } from '#lib/reader/position.ts';
import { parseChapter, rebuild, stylesOf } from '#lib/reader/sanitize.ts';
import { fetchPart, Gone } from './fetch.ts';
import * as store from './store.ts';
import type { Item, Part } from './store.ts';

/** More than any real book, and few enough that a hostile one can't fill a queue for good. */
const MOST_PARTS = 5000;

const MIME: Record<string, string> = {
	mp3: 'audio/mpeg',
	m4a: 'audio/mp4',
	m4b: 'audio/mp4',
	flac: 'audio/flac',
	aac: 'audio/aac',
	ogg: 'audio/ogg',
	opus: 'audio/ogg',
	wav: 'audio/wav'
};

function part(item: string, address: string, more: Partial<Part> = {}): Part {
	const url = new URL(address, location.origin);
	return {
		item,
		key: store.keyOf(url)!,
		from: more.from ?? address,
		got: 0,
		size: null,
		done: false,
		type: '',
		etag: null,
		optional: false,
		...more
	};
}

function coverOf(item: string, base: string, cover: { version: string } | null | undefined) {
	return cover
		? [part(item, `${base}/cover?size=large&v=${cover.version}`, { optional: true })]
		: [];
}

function editionOf(work: WorkDetail, id: string) {
	const edition = work.editions.find((e) => e.id === id);
	if (!edition || edition.status !== 'present') {
		throw new Error('The files of this book are not there at the moment.');
	}
	return edition;
}

const resource = (item: string, path: string) =>
	`/api/v1/editions/${item}/book/resource?${new URLSearchParams({ path })}`;

/**
 * Fetches what the server holds about the item and lists its parts. The chapters of an EPUB are
 * fetched on the way, since only they say which pictures and stylesheets are wanted.
 */
export async function prepare(
	item: Item,
	signal: AbortSignal,
	progress: (item: Item) => void
): Promise<void> {
	const { id } = item;
	const save = async (wanted: Part[], facts: Partial<Item> = {}) => {
		if (wanted.length > MOST_PARTS) throw new Error('This book has too many parts to keep.');
		const saved = await store.plan(id, wanted);
		if (!saved) throw new Gone();
		const changed = await store.change(id, (held) => {
			Object.assign(held, facts);
		});
		if (!changed) throw new Gone();
		progress(changed);
	};

	if (item.kind === 'episode') {
		const params = { path: { id } };
		const episode = await ok(api.GET('/api/v1/episodes/{id}', { params, signal }));
		const base = `/api/v1/podcasts/${item.page}`;
		await save(
			[
				part(id, `/api/v1/episodes/${id}/stream`, {
					// Saving a copy is not playing, and asks for the download permission.
					from: `/api/v1/episodes/${id}/stream?keep=true`
				}),
				...coverOf(id, base, episode.cover)
			],
			// The feed's word for the size is often wrong, so only the server's copy is trusted.
			{ episode, size: episode.episode.download === 'done' ? (episode.episode.size ?? null) : null }
		);
		return;
	}

	const work = await ok(
		api.GET('/api/v1/works/{id}', { params: { path: { id: item.page } }, signal })
	);
	const edition = editionOf(work, id);
	const covers = coverOf(id, `/api/v1/works/${work.id}`, work.cover);

	if (item.kind === 'audiobook') {
		// A book is kept all the same if its bookmarks can't be had.
		const bookmarks = await ok(
			api.GET('/api/v1/editions/{id}/bookmarks', { params: { path: { id } }, signal })
		).catch(() => undefined);
		const probe = new Audio();
		const tracks = tracksOf(edition.files);
		const unplayable = tracks.find((t) => !probe.canPlayType(MIME[t.format] ?? ''));
		if (tracks.length === 0 || unplayable) {
			throw new Error(
				`This browser can't play ${unplayable?.format.toUpperCase() ?? 'these'} files, so a copy would be of no use without a connection.`
			);
		}
		const sizes = tracks.map((t) => edition.files.find((f) => f.id === t.id)!.size);
		await save(
			[
				...tracks.map((t, i) =>
					part(id, `/api/v1/files/${t.id}/stream`, {
						// The route that asks for the download permission.
						from: `/api/v1/files/${t.id}/content`,
						size: sizes[i]!
					})
				),
				...covers
			],
			{ work, bookmarks, size: sizes.reduce((a, b) => a + b, 0) }
		);
		return;
	}

	const path = { id };
	const book = await ok(api.GET('/api/v1/editions/{id}/book', { params: { path }, signal }));
	// For use without a connection. A book is kept all the same if they can't be had.
	const annotations = await ok(
		api.GET('/api/v1/editions/{id}/annotations', { params: { path }, signal })
	).catch(() => undefined);
	if (book.format === 'pdf') {
		const file = edition.files[0]!;
		await save(
			[
				part(id, `/api/v1/editions/${id}/book/file`, {
					from: `/api/v1/files/${file.id}/content`,
					size: file.size
				}),
				...covers
			],
			{ work, book, annotations, size: file.size }
		);
		return;
	}
	if (book.format === 'comic') {
		const pages = Array.from({ length: book.pages }, (_, i) =>
			part(id, `/api/v1/editions/${id}/book/pages/${i + 1}`)
		);
		await save([...pages, ...covers], { work, book, annotations });
		return;
	}

	const chapters = book.chapters.map((c) => part(id, resource(id, c.path)));
	await save([...chapters, ...covers], { work, book, annotations });
	const wanted = new Map<string, Part>();
	const want = (name: string) => {
		const one = part(id, resource(id, name), { optional: true });
		if (wanted.size <= MOST_PARTS) wanted.set(one.key, one);
	};
	const inert = document.implementation.createHTMLDocument();
	for (const [index, chapter] of book.chapters.entries()) {
		signal.throwIfAborted();
		const held = (await store.parts(id)).find((p) => p.key === chapters[index]!.key);
		if (!held) throw new Gone();
		if (!held.done) await fetchPart(held, signal, progress);
		const copy = await store.kept(held.key);
		if (!copy) continue;
		const source = parseChapter(await copy.blob.text());
		for (const file of stylesOf(source, chapter.path).files) {
			if (resolvePath(chapter.path, file)) want(file);
		}
		// The same rules that show the chapter say which pictures it asks for.
		rebuild(source, inert, {
			chapter: chapter.path,
			image: (name) => {
				want(name);
				return '';
			}
		});
	}
	await save([...wanted.values()]);
}
