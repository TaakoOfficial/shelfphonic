/**
 * Where a highlight or bookmark is in the text of a chapter: the characters it covers, and
 * the words themselves with what surrounds them, so that it can be found again if the file
 * changes. See docs/decisions/0034-annotations.md.
 */

/** How much of the text around a place is kept with it. */
export const CONTEXT = 32;
/** The most that one highlight can cover. */
export const MOST_QUOTE = 2000;
/** How many words-worth of characters a bookmark keeps to be found by. */
export const BOOKMARK_WORDS = 80;
/** A quote at least this long says where it is by itself. */
const TELLING = 16;
/** A shorter one needs this much of its surroundings to match. */
const AGREEING = 6;

export interface Words {
	start: number;
	end: number;
	quote: string;
	prefix: string;
	suffix: string;
}

/** As the server gives it back, where empty surroundings may be left out. */
export type Kept = Omit<Words, 'prefix' | 'suffix'> & { prefix?: string; suffix?: string };

export interface Span {
	start: number;
	end: number;
}

/** A cut that doesn't leave half a character, which the server could not store. */
function between(text: string, at: number): number {
	const clamped = Math.min(Math.max(at, 0), text.length);
	const code = text.charCodeAt(clamped);
	return code >= 0xdc00 && code <= 0xdfff ? clamped - 1 : clamped;
}

const cut = (text: string, from: number, to: number) =>
	text.slice(between(text, from), between(text, to));

/** A selection without the space around it. Null if nothing is left. */
export function trimmed(text: string, start: number, end: number): Span | null {
	const inside = text.slice(start, end);
	const from = start + inside.length - inside.trimStart().length;
	const to = end - (inside.length - inside.trimEnd().length);
	return from < to ? { start: from, end: to } : null;
}

/** What is kept of a highlighted stretch. */
export function describe(text: string, start: number, end: number): Words {
	return {
		start,
		end,
		quote: cut(text, start, end),
		prefix: cut(text, start - CONTEXT, start),
		suffix: cut(text, end, end + CONTEXT)
	};
}

/** What is kept of a bookmarked place: the words that follow it. */
export function describeAt(text: string, start: number): Words {
	const at = between(text, start);
	return {
		start: at,
		end: at,
		quote: cut(text, at, at + BOOKMARK_WORDS),
		prefix: cut(text, at - CONTEXT, at),
		suffix: ''
	};
}

function agreement(text: string, at: number, words: Kept): number {
	let score = 0;
	const { prefix = '', suffix = '', quote } = words;
	for (let i = 1; i <= prefix.length && text[at - i] === prefix[prefix.length - i]; i++) score++;
	const after = at + quote.length;
	for (let i = 0; i < suffix.length && text[after + i] === suffix[i]; i++) score++;
	return score;
}

/**
 * Finds a place again. The words must be there; where they are there more than once, the
 * surroundings decide, then the nearness to where they were. Null rather than a guess.
 */
export function locate(text: string, words: Kept): Span | null {
	const { prefix = '', suffix = '' } = words;
	const length = words.end - words.start;
	if (!words.quote) {
		// Nothing but a position: a picture, or the end of a chapter.
		const same =
			words.start <= text.length &&
			text.slice(Math.max(words.start - prefix.length, 0), words.start) === prefix;
		return same ? { start: words.start, end: words.start } : null;
	}
	const wanted = Math.min(AGREEING, prefix.length + suffix.length);
	let best: { at: number; score: number } | null = null;
	for (let at = text.indexOf(words.quote), seen = 0; at >= 0 && seen < 1000; seen++) {
		const score = agreement(text, at, words);
		const nearer = best && Math.abs(at - words.start) < Math.abs(best.at - words.start);
		if (!best || score > best.score || (score === best.score && nearer)) best = { at, score };
		at = text.indexOf(words.quote, at + 1);
	}
	if (!best || (words.quote.length < TELLING && best.score < wanted)) return null;
	return { start: best.at, end: best.at + length };
}

/** The sentences of a paragraph, as places within the chapter it starts `from` in. */
export function sentences(paragraph: string, from: number): (Span & { text: string })[] {
	const split = new Intl.Segmenter(undefined, { granularity: 'sentence' });
	return Array.from(split.segment(paragraph)).flatMap(({ segment, index }) => {
		const span = trimmed(paragraph, index, index + segment.length);
		if (!span) return [];
		const end = between(paragraph, Math.min(span.end, span.start + MOST_QUOTE));
		return [{ start: from + span.start, end: from + end, text: paragraph.slice(span.start, end) }];
	});
}
