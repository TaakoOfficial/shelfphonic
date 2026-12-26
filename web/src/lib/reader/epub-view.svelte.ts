/**
 * Shows a book inside a frame that can't run scripts, either cut into pages, one chapter at a
 * time, or as one text to scroll, with the chapters around the one being read.
 */
import { api, ok, type Anchor, type Annotation, type Book } from '#lib/api/client.ts';
import {
	describe,
	describeAt,
	locate,
	MOST_QUOTE,
	sentences,
	trimmed,
	type Span,
	type Words
} from './anchor.ts';
import type { Stage } from './narrator.svelte.ts';
import { parseChapter, rebuild, safeRules, stylesOf } from './sanitize.ts';
import { epubAt, epubFraction, type Place } from './position.ts';
import type { Flow, Margins } from './settings.svelte.ts';

const GAP = 48;
/** How many chapters are kept in the scroll on each side of the one being read. */
const KEPT_AROUND = 2;
/** How long scrolling rests before the place is saved. */
const RESTED = 400;
/** How long after a chapter couldn't be fetched before it is asked for again. */
const RETRY = 3000;

/** Where to go in a chapter. */
export type Target =
	{ offset: number } | { anchor: string } | { within: number } | { end: true } | { start: true };

/** How the text is to look. */
export interface Look {
	/** Percent. */
	size: number;
	colours: Record<string, string>;
	spacing: number;
	margins: Margins;
	/** A CSS list of font families. */
	family: string;
	flow: Flow;
}

/** The reader's own typography. Colours come from the page around the frame. */
const BASE = `
	html, body { height: 100% !important; margin: 0 !important; padding: 0 !important;
		overflow: hidden !important; background: var(--paper) !important; }
	body { color: var(--text); font-family: var(--family); line-height: var(--spacing); }
	/* Lines much longer than this are tiring to follow. */
	reader-view { --edge: 1rem; --side: 1.25rem; --half: 20rem; display: block; position: absolute;
		inset: var(--edge) max(var(--side), 50% - var(--half)); overflow: hidden; }
	reader-view[data-margins='narrow'] { --edge: 0.5rem; --side: 0.5rem; --half: 26rem; }
	reader-view[data-margins='wide'] { --edge: 1.5rem; --side: 2.5rem; --half: 15rem; }
	reader-page { display: block; height: 100%; width: var(--width); column-width: var(--width);
		column-gap: ${GAP}px; column-fill: auto; overflow-wrap: break-word; }
	reader-view[data-flow='scroll'] { inset: 0; overflow: hidden auto; overflow-anchor: none; }
	/* At least a screen high, so that any place in a chapter can be brought to the top. */
	reader-view[data-flow='scroll'] reader-page { box-sizing: border-box; height: auto; width: auto;
		min-height: var(--height); column-width: auto; padding: var(--edge) 0;
		margin: 0 max(var(--side), 50% - var(--half)); }
	reader-note { display: block; padding: 1rem; text-align: center; }
	img { max-width: 100% !important; max-height: var(--height) !important; height: auto;
		object-fit: contain; break-inside: avoid; }
	pre { white-space: pre-wrap; }
	table { border-collapse: collapse; }
	td, th { border: 1px solid; padding: 0.25rem 0.5rem; }
	h1, h2, h3, h4 { line-height: 1.25; break-after: avoid; }
	a[data-path] { color: var(--link); text-decoration: underline; cursor: pointer; }
	:focus-visible { outline: 2px solid var(--link); }
	reader-mark { background: var(--mark-yellow); cursor: pointer; }
	reader-mark[data-colour='green'] { background: var(--mark-green); }
	reader-mark[data-colour='blue'] { background: var(--mark-blue); }
	reader-mark[data-colour='pink'] { background: var(--mark-pink); }
	reader-mark[data-noted] { border-bottom: 2px dotted currentColor; }
	[data-clip] { cursor: pointer; }
	/* What is being read aloud. */
	[data-narrated] { background: var(--narrated) !important; outline: 2px solid var(--link);
		outline-offset: 1px; }
`;

/** A passage chosen in the book, ready to be highlighted. */
export type Chosen = Words & { chapter: number; chapter_path: string; tooLong: boolean };

/** Which of the chapters' annotations are in them, and which can't be found. */
export interface Painted {
	found: string[];
	missing: string[];
}

type Texts = { node: Text; start: number }[];

/** Spaces between these are part of how they are put together, not text to mark. */
const STRUCTURE = 'table, thead, tbody, tfoot, tr, colgroup, ul, ol, dl';
const BLOCKS = 'p, li, h1, h2, h3, h4, h5, h6, blockquote, pre, dd, dt, td, th, figcaption, div';

/** A chapter as it is in the frame. */
interface Loaded {
	chapter: number;
	holder: HTMLElement;
	sheet: CSSStyleSheet;
}

export class EpubView implements Stage {
	chapter = $state(0);
	page = $state(0);
	pages = $state(1);
	loading = $state(true);
	error = $state('');
	/** Grows each time the text is replaced, so that it can be marked again. */
	shown = $state(0);
	/** How far into the chapter has been seen, when scrolling. */
	#within = $state(0);

	#frame: HTMLIFrameElement;
	#book: Book;
	#edition: string;
	#view!: HTMLElement;
	/** Stands in while there is no chapter to show. */
	#blank!: HTMLElement;
	/** What is in the frame, in the order of the book. One chapter only, when cut into pages. */
	#loaded: Loaded[] = [];
	#ours!: CSSStyleSheet;
	#flow: Flow = 'paged';
	// Nothing on screen follows this cache.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#styles = new Map<string, string[]>();
	/** The character that begins the page, which outlasts a change of size. */
	#offset = 0;
	#turn = 0;
	/** Changes when what is in the frame is thrown away. */
	#generation = 0;
	#asked: { chapter: number; target: Target; moved: boolean } | null = null;
	/** Where the reader itself last left the scroll, so that it is not taken for the person's. */
	#settled = 0;
	#ticking = false;
	#extending = false;
	#failedAt = 0;
	#saving: ReturnType<typeof setTimeout> | undefined;
	/** The frame is going away, and its sizes mean nothing any more. */
	#gone = false;
	#marks: Annotation[] = [];
	/** Annotations found in another chapter than the one they were made in. */
	// Nothing on screen follows this.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#found = new Map<string, number>();
	// Nothing on screen follows this.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#fonts = new Map<string, Promise<void>>();
	#onmove: (place: Place) => void;
	#onpaint: (result: Painted) => void;
	/** The latest going somewhere, which may still be fetching. */
	#arriving: Promise<void> = Promise.resolve();
	/** The person moved through the book themselves. */
	wandered: () => void = () => {};
	/** The elements of each chapter that can be played from. */
	// Nothing on screen follows this.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#offers = new Map<number, Set<string>>();
	/** What is being read aloud. */
	#spoken: { chapter: number; anchor: string } | null = null;

	constructor(
		frame: HTMLIFrameElement,
		book: Book,
		edition: string,
		onmove: (place: Place) => void,
		onpaint: (result: Painted) => void
	) {
		this.#frame = frame;
		this.#book = book;
		this.#edition = edition;
		this.#onmove = onmove;
		this.#onpaint = onpaint;
		const view = this.#document.createElement('reader-view');
		this.#view = view;
		this.#blank = this.#document.createElement('reader-page');
		view.append(this.#blank);
		this.#document.body.append(view);
		const Sheet = this.#window.CSSStyleSheet;
		this.#ours = new Sheet();
		this.#ours.replaceSync(BASE);
		this.#document.adoptedStyleSheets = [this.#ours];
		// A link focused on another page scrolls the view; follow it there.
		view.addEventListener('focusin', (event) => {
			if (this.#flow === 'scroll') return;
			view.scrollLeft = 0;
			this.#show(this.#pageOfNode(event.target as Node));
		});
		view.addEventListener('scroll', () => this.#scrolled(), { passive: true });
	}

	/** Saves a place still waiting to be saved. */
	destroy() {
		this.#generation++;
		this.#gone = true;
		if (this.#saving !== undefined) this.#report();
	}

	get #window(): Window & typeof globalThis {
		return this.#frame.contentWindow as Window & typeof globalThis;
	}

	/** The chapter being read. */
	get #holder(): HTMLElement {
		return this.#loaded.find((l) => l.chapter === this.chapter)?.holder ?? this.#blank;
	}

	get #document(): Document {
		return this.#frame.contentDocument!;
	}

	get #sizes(): number[] {
		return this.#book.chapters.map((c) => c.size);
	}

	/** How much is read once this page has been. */
	get fraction(): number {
		const within = this.#flow === 'scroll' ? this.#within : (this.page + 1) / this.pages;
		return epubFraction(this.#sizes, this.chapter, within);
	}

	/** Whether this page is at or past a marked place. One that isn't there is the chapter's top. */
	reached(anchor: string): boolean {
		const element = this.#element(this.#holder, anchor);
		if (!element) return true;
		if (this.#flow === 'paged') return this.#pageOfNode(element) <= this.page;
		return element.getBoundingClientRect().top < this.#view.getBoundingClientRect().bottom;
	}

	#element(holder: HTMLElement, id: string): HTMLElement | null {
		return id ? holder.querySelector<HTMLElement>(`#${CSS.escape(id)}`) : null;
	}

	/** Takes up a font of the person's own. Its bytes are handed over: nothing is fetched. */
	font(family: string, bytes: () => Promise<ArrayBuffer>): Promise<void> {
		let added = this.#fonts.get(family);
		if (!added) {
			added = (async () => {
				const face = new this.#window.FontFace(family, await bytes());
				await face.load();
				this.#document.fonts.add(face);
				this.layout();
			})();
			// It can be tried again, with a connection.
			added.catch(() => this.#fonts.delete(family));
			this.#fonts.set(family, added);
		}
		return added;
	}

	/** Takes up the chosen typography, colours and layout. */
	style({ size, colours, spacing, margins, family, flow }: Look) {
		const root = this.#document.documentElement;
		for (const [name, value] of Object.entries(colours)) root.style.setProperty(name, value);
		root.style.fontSize = `${size}%`;
		root.style.setProperty('--spacing', String(spacing));
		root.style.setProperty('--family', family);
		this.#view.dataset.margins = margins;
		this.#view.dataset.flow = flow;
		if (flow === 'scroll') {
			// Reached by keyboard, as anything that scrolls should be.
			this.#view.tabIndex = 0;
			this.#view.setAttribute('role', 'region');
			this.#view.setAttribute('aria-label', 'Text of the book');
		} else {
			for (const name of ['tabindex', 'role', 'aria-label']) this.#view.removeAttribute(name);
		}
		if (flow === this.#flow) return this.layout();
		this.#flow = flow;
		this.#view.scrollTop = 0;
		if (!this.#asked) return;
		const { chapter, target, moved } = this.#asked;
		if (this.loading) void this.goTo(chapter, target, moved);
		else void this.goTo(this.chapter, { offset: this.#offset }, false, true);
	}

	/** Lays the chapters out again, staying at the same words. */
	layout() {
		if (this.loading || this.error) return;
		this.#measure();
		if (this.#flow === 'paged') return this.#show(this.#pageOfOffset(this.#offset));
		this.#place({ offset: this.#offset });
	}

	goTo(chapter: number, target: Target, moved = false, again = false): Promise<void> {
		// Said at once: what follows the voice must not pull the page back while this loads.
		if (moved) this.wandered();
		return (this.#arriving = this.#goTo(chapter, target, moved, again));
	}

	/** Resolves once the latest place asked for is on screen. */
	settled(): Promise<void> {
		return this.#arriving;
	}

	async #goTo(chapter: number, target: Target, moved: boolean, again: boolean) {
		const turn = ++this.#turn;
		const at = Math.min(Math.max(chapter, 0), this.#book.chapters.length - 1);
		this.#asked = { chapter: at, target, moved };
		clearTimeout(this.#saving);
		this.#saving = undefined;
		this.error = '';
		// Already in the scroll, with what follows it: there is nothing to fetch.
		const has = (i: number) => this.#loaded.some((l) => l.chapter === i);
		const next = at + 1 === this.#book.chapters.length || has(at + 1);
		if (!again && !this.loading && this.#flow === 'scroll' && has(at) && next) {
			this.chapter = at;
			this.#place(target);
			if (moved) this.#report();
			return void this.#extend();
		}
		this.loading = true;
		this.#generation++;
		try {
			// The chapter after comes too when scrolling, or the end of this one could not be
			// brought to the top of the screen.
			const wanted =
				this.#flow === 'scroll' && at + 1 < this.#book.chapters.length ? [at, at + 1] : [at];
			const made = await Promise.all(
				wanted.map((i) =>
					this.#build(i).catch((error: unknown) => {
						if (i === at) throw error;
						return null;
					})
				)
			);
			if (turn !== this.#turn) return;
			this.#loaded = made.filter((l) => l !== null);
			this.#adopt();
			this.#view.replaceChildren(...this.#loaded.map((l) => l.holder));
			for (const loaded of this.#loaded) this.#dress(loaded);
			this.#holder.style.transform = '';
			this.chapter = at;
			this.#measure();
			await Promise.all(this.#loaded.map((l) => this.#pictures(l.holder)));
			if (turn !== this.#turn) return;
			this.loading = false;
			this.shown++;
			this.#measure();
			if (this.#flow === 'scroll') this.#place(target);
			else {
				let page = 0;
				if ('end' in target) page = this.pages - 1;
				else if ('within' in target) page = Math.floor(target.within * this.pages);
				else if ('offset' in target) page = this.#pageOfOffset(target.offset);
				else if ('anchor' in target) {
					const element = this.#element(this.#holder, target.anchor);
					if (element) page = this.#pageOfNode(element);
				}
				this.#show(page);
				// Where the person asked to be is kept exactly, so that it does not creep.
				this.#offset = 'offset' in target ? target.offset : this.#offsetOfPage(this.page);
			}
			if (moved) this.#report();
			void this.#extend();
		} catch (error) {
			if (turn !== this.#turn) return;
			this.loading = false;
			this.#loaded = [];
			this.#blank.replaceChildren();
			this.#view.replaceChildren(this.#blank);
			this.error = error instanceof Error ? error.message : 'This part could not be opened.';
		}
	}

	/** Fetches a chapter and builds it again, not yet in the frame. */
	async #build(chapter: number): Promise<Loaded> {
		const path = this.#book.chapters[chapter]!.path;
		const source = parseChapter(await this.#fetch(path));
		const { files, inline } = stylesOf(source, path);
		const rules = await Promise.all(files.map((file) => this.#rules(file)));
		const all = [...rules.flat(), ...inline.flatMap(safeRules)];
		const sheet = new this.#window.CSSStyleSheet();
		// With several chapters in the frame, one's styles are kept to itself where the
		// browser can do that.
		const scoped = this.#flow === 'scroll' && 'CSSScopeRule' in this.#window;
		for (const rule of scoped
			? [`@scope (reader-page[data-chapter="${chapter}"]) {${all.join('\n')}}`]
			: all) {
			try {
				sheet.insertRule(rule, sheet.cssRules.length);
			} catch {
				/* a selector this browser doesn't know */
			}
		}
		const holder = this.#document.createElement('reader-page');
		holder.dataset.chapter = String(chapter);
		holder.append(
			rebuild(source, this.#document, { chapter: path, image: (name) => this.#address(name) })
		);
		return { chapter, holder, sheet };
	}

	#adopt() {
		this.#document.adoptedStyleSheets = [...this.#loaded.map((l) => l.sheet), this.#ours];
	}

	/** A screen or a page on. */
	next() {
		if (this.loading) return;
		if (this.#flow === 'scroll') {
			const { scrollTop, scrollHeight, clientHeight } = this.#view;
			const last = this.#loaded.at(-1)?.chapter === this.#book.chapters.length - 1;
			// Already at the end of the book: say that it has been read.
			if (last && scrollTop + clientHeight >= scrollHeight - 1) return this.#report();
			this.#view.scrollTop += Math.max(clientHeight - 48, 48);
			return void this.#extend();
		}
		if (this.page < this.pages - 1) this.#turnTo(this.page + 1);
		else if (this.chapter < this.#book.chapters.length - 1) {
			void this.goTo(this.chapter + 1, { start: true }, true);
		} else this.#report();
	}

	previous() {
		if (this.loading) return;
		if (this.#flow === 'scroll') {
			this.#view.scrollTop -= Math.max(this.#view.clientHeight - 48, 48);
			return void this.#extend();
		}
		if (this.page > 0) this.#turnTo(this.page - 1);
		else if (this.chapter > 0) void this.goTo(this.chapter - 1, { end: true }, true);
	}

	/** A few lines up or down, when scrolling. */
	nudge(direction: 1 | -1) {
		if (this.loading || this.#flow !== 'scroll') return;
		this.#view.scrollTop += direction * 64;
		void this.#extend();
	}

	/** Goes this far into the whole book. */
	seek(fraction: number) {
		const { chapter, within } = epubAt(this.#sizes, fraction);
		void this.goTo(chapter, { within }, true);
	}

	/** Follows a link inside the book, if it leads to a chapter. */
	follow(path: string, anchor: string) {
		const chapter = this.#book.chapters.findIndex((c) => c.path === path);
		if (chapter >= 0) void this.goTo(chapter, anchor ? { anchor } : { start: true }, true);
	}

	/** Where a place belongs: by the chapter's name, which outlasts a change of order. */
	chapterOf(anchor: Anchor): number {
		const named = this.#book.chapters.findIndex((c) => c.path === anchor.chapter_path);
		return named >= 0 ? named : Math.min(anchor.chapter, this.#book.chapters.length - 1);
	}

	get #text(): string {
		return this.#holder.textContent ?? '';
	}

	#here(words: Words, tooLong = false, chapter = this.chapter): Chosen {
		const chapter_path = this.#book.chapters[chapter]!.path;
		return { ...words, chapter, chapter_path, tooLong };
	}

	/** The words the person has selected, or null. */
	selection(): Chosen | null {
		const selection = this.#document.getSelection();
		if (this.loading || !selection || selection.isCollapsed || !selection.rangeCount) return null;
		const range = selection.getRangeAt(0);
		// A passage that crosses two chapters can't be marked.
		const within = this.#loaded.find((l) => l.holder.contains(range.commonAncestorContainer));
		if (!within) return null;
		const before = this.#document.createRange();
		before.setStart(within.holder, 0);
		before.setEnd(range.startContainer, range.startOffset);
		const from = before.toString().length;
		const text = within.holder.textContent ?? '';
		const span = trimmed(text, from, from + range.toString().length);
		if (!span) return null;
		const tooLong = span.end - span.start > MOST_QUOTE;
		const words = describe(text, span.start, tooLong ? span.start : span.end);
		return this.#here(words, tooLong, within.chapter);
	}

	/** Selects a stretch of this chapter, as dragging over it would. */
	choose({ start, end }: Span): Chosen {
		const range = this.#document.createRange();
		const texts = this.#texts();
		const at = (offset: number) => texts[texts.findLastIndex((t) => t.start < offset)]!;
		const first = texts[texts.findLastIndex((t) => t.start <= start)]!;
		const last = at(end);
		range.setStart(first.node, start - first.start);
		range.setEnd(last.node, end - last.start);
		const selection = this.#document.getSelection()!;
		selection.removeAllRanges();
		selection.addRange(range);
		return this.#here(describe(this.#text, start, end));
	}

	unchoose() {
		this.#document.getSelection()?.removeAllRanges();
	}

	/** The sentences that begin on this page, for choosing one without a pointer. */
	sentences(): (Span & { text: string })[] {
		const texts = this.#texts();
		const paragraphs: { block: Element | null; text: string; start: number }[] = [];
		for (const { node, start } of texts) {
			const block = node.parentElement!.closest(BLOCKS);
			const last = paragraphs.at(-1);
			if (last && last.block === block) last.text += node.data;
			else paragraphs.push({ block, text: node.data, start });
		}
		return paragraphs
			.flatMap((p) => sentences(p.text, p.start))
			.filter((s) => this.#onScreen(texts, s.start));
	}

	#onScreen(texts: Texts, offset: number): boolean {
		// A place at the very end of a chapter is on the page with its last character.
		const at = this.#clamped(texts, offset);
		if (this.#flow === 'paged') return this.#columnAt(texts, at) === this.page;
		const rect = this.#rectAt(texts, at);
		const view = this.#view.getBoundingClientRect();
		return !!rect && rect.top >= view.top - 1 && rect.top < view.bottom;
	}

	/** This page, as something to bookmark. */
	bookmark(): Chosen {
		const start = this.#flow === 'paged' ? this.#offsetOfPage(this.page) : this.#offsetAtTop();
		return this.#here(describeAt(this.#text, start));
	}

	/** Whether a place is on the page being shown. */
	showing(anchor: Anchor): boolean {
		if (this.loading) return false;
		const chapter = this.chapterOf(anchor);
		const loaded = this.#loaded.find((l) => l.chapter === chapter);
		if (!loaded || (this.#flow === 'paged' && chapter !== this.chapter)) return false;
		const found = locate(loaded.holder.textContent ?? '', anchor);
		return found !== null && this.#onScreen(this.#texts(loaded.holder), found.start);
	}

	/**
	 * Marks the highlights of the chapters shown. Gives back those that belong here and can't
	 * be found. The text is split but not changed, so places keep their offsets.
	 */
	paint(annotations: Annotation[]): Painted {
		this.#marks = annotations;
		const result: Painted = { found: [], missing: [] };
		if (this.loading || this.error) return result;
		for (const loaded of this.#loaded) this.#paintOne(loaded, result);
		return result;
	}

	#paintOne({ chapter, holder }: Loaded, result: Painted) {
		const marked = holder.querySelectorAll('reader-mark');
		for (const mark of marked) mark.replaceWith(...mark.childNodes);
		if (marked.length) holder.normalize();
		const text = holder.textContent ?? '';
		for (const { id, kind, anchor, colour, note } of this.#marks) {
			if (!anchor) continue;
			if ((this.#found.get(id) ?? this.chapterOf(anchor)) !== chapter) continue;
			const span = locate(text, anchor);
			result[span ? 'found' : 'missing'].push(id);
			if (span && kind === 'highlight') {
				this.#mark(holder, span, { id, colour: colour!, noted: !!note });
			}
		}
	}

	#mark(
		holder: HTMLElement,
		{ start, end }: Span,
		mark: { id: string; colour: string; noted: boolean }
	) {
		for (const { node, start: at } of this.#texts(holder)) {
			const from = Math.max(start - at, 0);
			const to = Math.min(end - at, node.length);
			if (from >= to) continue;
			if (!node.data.trim() && node.parentElement?.matches(STRUCTURE)) continue;
			if (to < node.length) node.splitText(to);
			const part = from > 0 ? node.splitText(from) : node;
			const element = this.#document.createElement('reader-mark');
			element.dataset.id = mark.id;
			element.dataset.colour = mark.colour;
			if (mark.noted) element.dataset.noted = '';
			part.replaceWith(element);
			element.append(part);
		}
	}

	/** The text of a chapter that isn't being shown, rebuilt where nothing loads. */
	async #textOf(chapter: number): Promise<string> {
		const path = this.#book.chapters[chapter]!.path;
		const source = parseChapter(await this.#fetch(path));
		const inert = document.implementation.createHTMLDocument('');
		const built = rebuild(source, inert, { chapter: path, image: (name) => this.#address(name) });
		return built.textContent ?? '';
	}

	/**
	 * Goes to an annotation: in the chapter it was made in, or else wherever else its words
	 * are. 'missing' if they are nowhere, 'failed' if the book couldn't all be looked through.
	 */
	async goToPlace(id: string, anchor: Anchor): Promise<'shown' | 'missing' | 'failed'> {
		const first = this.chapterOf(anchor);
		const rest = this.#book.chapters
			.map((_, i) => i)
			.filter((i) => i !== first)
			.sort((a, b) => Math.abs(a - first) - Math.abs(b - first));
		const turn = this.#turn;
		let failed = false;
		// An empty quote says only where, not what, so it isn't looked for elsewhere.
		for (const chapter of anchor.quote ? [first, ...rest] : [first]) {
			let text: string;
			try {
				const here = this.#loaded.find((l) => l.chapter === chapter);
				text = here && !this.loading ? here.holder.textContent! : await this.#textOf(chapter);
			} catch {
				failed = true;
				continue;
			}
			// The person has gone somewhere else meanwhile.
			if (turn !== this.#turn) return 'shown';
			const span = locate(text, anchor);
			if (!span) continue;
			this.#found.set(id, chapter);
			await this.goTo(chapter, { offset: span.start }, true);
			return 'shown';
		}
		return failed ? 'failed' : 'missing';
	}

	/** The character of the chapter on screen that the screen begins with. */
	get offset(): number {
		return this.#offset;
	}

	offer(chapter: number, anchors: string[]) {
		const before = this.#offers.get(chapter);
		if (before?.size === anchors.length && anchors.every((a) => before.has(a))) return;
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		this.#offers.set(chapter, new Set(anchors));
		for (const loaded of this.#loaded) this.#dress(loaded);
	}

	hush() {
		this.#offers.clear();
		this.#spoken = null;
		for (const loaded of this.#loaded) this.#dress(loaded);
	}

	/** Marks what can be played, and what is playing, in a chapter as it is now. */
	#dress({ chapter, holder }: Loaded) {
		for (const element of holder.querySelectorAll<HTMLElement>('[data-clip]')) {
			delete element.dataset.clip;
			delete element.dataset.narrated;
			element.removeAttribute('aria-current');
		}
		const anchors = this.#offers.get(chapter);
		if (!anchors?.size) return;
		for (const element of holder.querySelectorAll<HTMLElement>('[id]')) {
			if (!anchors.has(element.id)) continue;
			element.dataset.clip = element.id;
			if (this.#spoken?.chapter === chapter && this.#spoken.anchor === element.id) {
				this.#light(element);
			}
		}
	}

	#light(element: HTMLElement) {
		element.dataset.narrated = '';
		element.setAttribute('aria-current', 'true');
	}

	async show(chapter: number): Promise<boolean> {
		const there = this.#loaded.some((l) => l.chapter === chapter);
		if (there && !this.error && (this.#flow === 'scroll' || chapter === this.chapter)) return true;
		await this.goTo(chapter, { start: true });
		return !this.error;
	}

	spans(chapter: number, anchors: string[]): Map<string, Span> {
		// Built and thrown away here; nothing follows it.
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const found = new Map<string, Span>();
		const holder = this.#loaded.find((l) => l.chapter === chapter)?.holder;
		if (!holder) return found;
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const wanted = new Set(anchors);
		const walker = this.#document.createTreeWalker(
			holder,
			NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT
		);
		let at = 0;
		for (let node = walker.nextNode(); node; node = walker.nextNode()) {
			if (node.nodeType === Node.TEXT_NODE) at += (node as Text).length;
			else if (wanted.has((node as Element).id)) {
				found.set((node as Element).id, { start: at, end: at + node.textContent!.length });
			}
		}
		return found;
	}

	speak(chapter: number, anchor: string | null, follow: boolean) {
		const current = this.#view.querySelector<HTMLElement>('[data-narrated]');
		if (current) {
			delete current.dataset.narrated;
			current.removeAttribute('aria-current');
		}
		this.#spoken = anchor === null ? null : { chapter, anchor };
		const loaded = this.#loaded.find((l) => l.chapter === chapter);
		if (!loaded || this.loading || (this.#flow === 'paged' && chapter !== this.chapter))
			return null;
		const element = anchor === null ? loaded.holder : this.#element(loaded.holder, anchor);
		if (!element) return null;
		if (anchor !== null) this.#light(element);
		let start = 0;
		if (anchor !== null) {
			const before = this.#document.createRange();
			before.setStart(loaded.holder, 0);
			before.setEndBefore(element);
			start = before.toString().length;
		}
		let turned = false;
		const rects = Array.from(element.getClientRects());
		const first = rects[0];
		if (follow && first && this.#flow === 'paged') {
			// A sentence that began on the page before is left where it can be seen.
			if (!rects.some((rect) => this.#column(rect) === this.page)) {
				this.#show(this.#column(first));
				turned = true;
			}
			this.#offset = this.#column(first) === this.page ? start : this.#offsetOfPage(this.page);
		} else if (follow && first) {
			const view = this.#view.getBoundingClientRect();
			if (!rects.some((rect) => rect.top >= view.top - 1 && rect.bottom <= view.bottom + 1)) {
				this.#view.scrollTop += first.top - view.top - view.height / 4;
				this.#settled = this.#view.scrollTop;
				this.#read();
				turned = true;
				void this.#extend();
			}
			this.#offset = this.chapter === chapter ? start : this.#offsetAtTop();
		}
		return { place: { location: `${chapter}:${start}`, fraction: this.fraction }, turned };
	}

	#turnTo(page: number) {
		this.#show(page);
		this.#offset = this.#offsetOfPage(this.page);
		this.#report();
	}

	#report() {
		clearTimeout(this.#saving);
		this.#saving = undefined;
		this.wandered();
		this.#onmove({ location: `${this.chapter}:${this.#offset}`, fraction: this.fraction });
	}

	/** Brings a place to the top of the scroll. */
	#place(target: Target) {
		const holder = this.#holder;
		const view = this.#view.getBoundingClientRect();
		const box = holder.getBoundingClientRect();
		let top = box.top;
		if ('within' in target) top += target.within * box.height;
		else if ('end' in target) top = box.bottom - view.height;
		else if ('anchor' in target) {
			top = this.#element(holder, target.anchor)?.getBoundingClientRect().top ?? top;
		} else if ('offset' in target && target.offset > 0) {
			const texts = this.#texts(holder);
			top = this.#rectAt(texts, this.#clamped(texts, target.offset))?.top ?? top;
		}
		this.#view.scrollTop += top - view.top;
		this.#settled = this.#view.scrollTop;
		this.#read();
		this.#offset = 'offset' in target ? target.offset : this.#offsetAtTop();
	}

	/** Works out from the scroll which chapter is being read, and how much of it has been. */
	#read() {
		const view = this.#view.getBoundingClientRect();
		const current =
			this.#loaded.findLast((l) => l.holder.getBoundingClientRect().top <= view.top + 1) ??
			this.#loaded[0];
		if (!current) return;
		this.chapter = current.chapter;
		const box = current.holder.getBoundingClientRect();
		const height = Math.max(view.height, 1);
		this.pages = Math.max(1, Math.ceil((box.height - 1) / height));
		this.page = Math.min(
			Math.max(Math.floor((view.top - box.top + 1) / height), 0),
			this.pages - 1
		);
		this.#within = Math.min(Math.max((view.bottom - box.top + 1) / box.height, 0), 1);
	}

	#scrolled() {
		if (this.#ticking || this.#flow !== 'scroll') return;
		this.#ticking = true;
		requestAnimationFrame(() => {
			this.#ticking = false;
			if (this.#gone || this.loading || this.error || this.#flow !== 'scroll') return;
			// Not where the reader left it, so it was the person who moved.
			if (Math.abs(this.#view.scrollTop - this.#settled) >= 1) {
				this.#settled = this.#view.scrollTop;
				this.#read();
				this.#offset = this.#offsetAtTop();
				this.wandered();
				clearTimeout(this.#saving);
				this.#saving = setTimeout(() => this.#report(), RESTED);
			}
			void this.#extend();
		});
	}

	/** Changes what is in the scroll without moving the words being read. */
	#steadily(change: () => void) {
		const holder = this.#holder;
		const before = holder.getBoundingClientRect().top;
		change();
		const was = this.#view.scrollTop;
		this.#view.scrollTop += holder.getBoundingClientRect().top - before;
		this.#settled += this.#view.scrollTop - was;
	}

	/** Adds the chapter the person is coming to, and lets go of those left far behind. */
	async #extend() {
		if (this.#gone || this.#extending || this.#flow !== 'scroll') return;
		if (this.loading || this.error) return;
		const first = this.#loaded[0]?.chapter;
		const last = this.#loaded.at(-1)?.chapter;
		if (first === undefined || last === undefined) return;
		const { scrollTop, scrollHeight, clientHeight } = this.#view;
		let at: number;
		if (
			last < this.#book.chapters.length - 1 &&
			last < this.chapter + KEPT_AROUND &&
			scrollHeight - scrollTop - clientHeight < clientHeight * 1.5
		) {
			at = last + 1;
		} else if (first > 0 && first >= this.chapter && scrollTop < clientHeight) at = first - 1;
		else return this.#trim();
		if (Date.now() - this.#failedAt < RETRY) return;
		this.#extending = true;
		const generation = this.#generation;
		let added = false;
		try {
			const made = await this.#build(at);
			await this.#pictures(made.holder);
			if (generation === this.#generation) {
				this.#view.querySelector('reader-note')?.remove();
				this.#steadily(() => {
					if (at < first) {
						this.#loaded.unshift(made);
						this.#view.prepend(made.holder);
					} else {
						this.#loaded.push(made);
						this.#view.append(made.holder);
					}
					this.#adopt();
				});
				this.#dress(made);
				const result: Painted = { found: [], missing: [] };
				this.#paintOne(made, result);
				this.#onpaint(result);
				added = true;
			}
		} catch {
			this.#failedAt = Date.now();
			if (generation === this.#generation && !this.#view.querySelector('reader-note')) {
				const note = this.#document.createElement('reader-note');
				note.setAttribute('role', 'status');
				note.textContent =
					'This part could not be loaded. Scroll on with the button below to try again.';
				this.#steadily(() => (at < first ? this.#view.prepend(note) : this.#view.append(note)));
			}
		} finally {
			this.#extending = false;
		}
		// Short chapters may not fill the room there is; and another place may have been asked
		// for while this one was on its way.
		if (added || generation !== this.#generation) await this.#extend();
	}

	#trim() {
		const selected = this.#document.getSelection();
		const far = this.#loaded.filter(
			(l) =>
				Math.abs(l.chapter - this.chapter) > KEPT_AROUND &&
				!(selected && !selected.isCollapsed && selected.containsNode(l.holder, true))
		);
		// Only from the ends, so that what is shown stays one run of chapters.
		const gone = far.filter(
			(l) => l === this.#loaded[0] || l === this.#loaded[this.#loaded.length - 1]
		);
		if (!gone.length) return;
		this.#steadily(() => {
			for (const { holder } of gone) holder.remove();
			this.#loaded = this.#loaded.filter((l) => !gone.includes(l));
			this.#adopt();
		});
	}

	#address(path: string): string {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const query = new URLSearchParams({ path });
		return `${location.origin}/api/v1/editions/${this.#edition}/book/resource?${query}`;
	}

	async #fetch(path: string): Promise<string> {
		return ok<string>(
			api.GET('/api/v1/editions/{id}/book/resource', {
				params: { path: { id: this.#edition }, query: { path } },
				parseAs: 'text'
			}) as Promise<{ data?: string; error?: unknown; response: Response }>
		);
	}

	async #rules(path: string): Promise<string[]> {
		let rules = this.#styles.get(path);
		if (!rules) {
			// A missing stylesheet is no reason to keep someone from their book.
			rules = safeRules(await this.#fetch(path).catch(() => ''));
			this.#styles.set(path, rules);
		}
		return rules;
	}

	/** Pages can only be counted once the pictures have their size. */
	async #pictures(holder: HTMLElement) {
		const loaded = Array.from(holder.querySelectorAll('img'), (image) =>
			image.decode().catch(() => undefined)
		);
		await Promise.race([Promise.all(loaded), new Promise((done) => setTimeout(done, 5000))]);
	}

	#size(): { width: number; height: number } {
		return { width: this.#view.clientWidth, height: this.#view.clientHeight };
	}

	#measure() {
		const { width, height } = this.#size();
		const root = this.#document.documentElement;
		root.style.setProperty('--width', `${width}px`);
		root.style.setProperty('--height', `${height}px`);
		if (this.#flow === 'scroll') return;
		this.#holder.style.transform = '';
		this.pages = Math.max(1, Math.round((this.#holder.scrollWidth + GAP) / (width + GAP)));
	}

	#show(page: number) {
		this.page = Math.min(Math.max(page, 0), this.pages - 1);
		const rtl = this.#document.documentElement.dir === 'rtl';
		const shift = this.page * (this.#size().width + GAP);
		this.#holder.style.transform = `translateX(${rtl ? shift : -shift}px)`;
	}

	#column(rect: DOMRect): number {
		const whole = this.#holder.getBoundingClientRect();
		const rtl = this.#document.documentElement.dir === 'rtl';
		const distance = rtl ? whole.right - rect.right : rect.left - whole.left;
		return Math.floor((distance + 1) / (this.#size().width + GAP));
	}

	#pageOfNode(node: Node): number {
		const element = node instanceof this.#frame.contentWindow!.window.Element ? node : null;
		const rect = element?.getClientRects()[0];
		return rect ? this.#column(rect) : 0;
	}

	#texts(holder: HTMLElement = this.#holder): Texts {
		const walker = this.#document.createTreeWalker(holder, NodeFilter.SHOW_TEXT);
		const texts = [];
		let start = 0;
		for (let node = walker.nextNode(); node; node = walker.nextNode()) {
			texts.push({ node: node as Text, start });
			start += (node as Text).length;
		}
		return texts;
	}

	/** Where a character is, or the next one that takes up space. */
	#rectAt(texts: Texts, offset: number): DOMRect | null {
		const range = this.#document.createRange();
		let index = texts.findLastIndex((t) => t.start <= offset);
		for (
			let at = offset - (texts[index]?.start ?? 0);
			index >= 0 && index < texts.length;
			index++
		) {
			const { node } = texts[index]!;
			for (; at < node.length; at++) {
				range.setStart(node, at);
				range.setEnd(node, at + 1);
				const rect = range.getClientRects()[0];
				if (rect?.width) return rect;
			}
			at = 0;
		}
		return null;
	}

	/** The page a character is on. */
	#columnAt(texts: Texts, offset: number): number {
		const rect = this.#rectAt(texts, offset);
		return rect ? this.#column(rect) : this.pages;
	}

	#clamped(texts: Texts, offset: number): number {
		const last = texts.at(-1);
		return last ? Math.max(Math.min(offset, last.start + last.node.length - 1), 0) : 0;
	}

	#pageOfOffset(offset: number): number {
		const texts = this.#texts();
		if (!texts.length) return 0;
		return this.#columnAt(texts, this.#clamped(texts, offset));
	}

	/** The first character on a page. */
	#offsetOfPage(page: number): number {
		const texts = this.#texts();
		const last = texts.at(-1);
		if (page === 0 || !last) return 0;
		let [low, high] = [0, last.start + last.node.length];
		while (low < high) {
			const middle = (low + high) >> 1;
			if (this.#columnAt(texts, middle) < page) low = middle + 1;
			else high = middle;
		}
		return low;
	}

	/** The first character below the top of the scroll. */
	#offsetAtTop(): number {
		const holder = this.#holder;
		const top = this.#view.getBoundingClientRect().top + 1;
		const texts = this.#texts(holder);
		const last = texts.at(-1);
		if (!last || holder.getBoundingClientRect().top >= top - 2) return 0;
		let [low, high] = [0, last.start + last.node.length];
		while (low < high) {
			const middle = (low + high) >> 1;
			const rect = this.#rectAt(texts, middle);
			if (rect && rect.bottom <= top) low = middle + 1;
			else high = middle;
		}
		return low;
	}
}
