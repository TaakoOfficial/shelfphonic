/** Places in a book. See docs/decisions/0010-reading.md for what a location means. */

/** Where a reader is, as it is saved. */
export interface Place {
	location: string;
	fraction: number;
}

/** An EPUB location: the chapter, and the character in it that begins the page. */
export function parseEpubLocation(location: string | undefined): {
	chapter: number;
	offset: number;
} {
	const match = /^(\d+):(\d+)$/.exec(location ?? '');
	return { chapter: Number(match?.[1] ?? 0), offset: Number(match?.[2] ?? 0) };
}

/**
 * Where to open an EPUB at a saved location. One taken from KOReader is an estimate,
 * `chapter:~fraction` or `~fraction`: the chapter is certain if given, and the point in it
 * follows from how far through the whole book the place was.
 */
export function epubTarget(
	location: string | undefined,
	sizes: number[]
): { chapter: number; target: { offset: number } | { within: number } } {
	const match = /^(?:(\d+):)?~(\d+(?:\.\d+)?)$/.exec(location ?? '');
	if (!match) {
		const { chapter, offset } = parseEpubLocation(location);
		return { chapter, target: { offset } };
	}
	const guess = epubAt(sizes, Number(match[2]));
	const chapter = match[1] === undefined ? guess.chapter : Number(match[1]);
	// An estimate that falls outside the known chapter is held at its nearer end.
	const within = chapter === guess.chapter ? guess.within : chapter > guess.chapter ? 0 : 0.999;
	return { chapter, target: { within: Math.min(within, 0.999) } };
}

/** A page number, kept within the book. */
export function parsePage(location: string | undefined, pages: number): number {
	const page = Math.trunc(Number(location));
	return Math.min(Math.max(Number.isFinite(page) ? page : 1, 1), Math.max(pages, 1));
}

/** How much of the book is read with a chapter shown `within` it, from 0 to 1. */
export function epubFraction(sizes: number[], chapter: number, within: number): number {
	const total = sizes.reduce((sum, size) => sum + size, 0);
	if (total === 0) return 0;
	const before = sizes.slice(0, chapter).reduce((sum, size) => sum + size, 0);
	// The last page of the last chapter is exactly the end.
	if (chapter === sizes.length - 1 && within >= 1) return 1;
	return Math.min((before + (sizes[chapter] ?? 0) * within) / total, 1);
}

/** The chapter and the point in it that lie this far into the book. */
export function epubAt(sizes: number[], fraction: number): { chapter: number; within: number } {
	const total = sizes.reduce((sum, size) => sum + size, 0);
	let left = Math.min(Math.max(fraction, 0), 1) * total;
	for (const [chapter, size] of sizes.entries()) {
		if (left < size || chapter === sizes.length - 1) {
			return { chapter, within: size ? Math.min(left / size, 1) : 0 };
		}
		left -= size;
	}
	return { chapter: 0, within: 0 };
}

/** The pages shown together. With two, the cover stands alone, as in a printed book. */
export function spreadAt(page: number, pages: number, double: boolean): number[] {
	if (!double || page === 1) return [page];
	const first = page % 2 === 0 ? page : page - 1;
	return first < pages ? [first, first + 1] : [first];
}

/**
 * A link inside a book, resolved against the file it is in. Null for anything that leads
 * outside the book.
 */
export function resolvePath(from: string, href: string): { path: string; anchor: string } | null {
	const link = href.trim();
	if (/^[a-z][a-z0-9+.-]*:/i.test(link) || /^[/\\]{2}/.test(link)) return null;
	try {
		const base = `http://book.invalid/${from.split('/').map(encodeURIComponent).join('/')}`;
		const url = new URL(link, base);
		if (url.host !== 'book.invalid') return null;
		return {
			path: decodeURIComponent(url.pathname.slice(1)),
			anchor: decodeURIComponent(url.hash.slice(1))
		};
	} catch {
		return null;
	}
}
