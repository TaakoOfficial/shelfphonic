/** Shows one chapter at a time inside a frame that can't run scripts, cut into pages. */
import { api, ok, type Book } from '#lib/api/client.ts';
import { parseChapter, rebuild, safeRules, stylesOf } from './sanitize.ts';
import { epubAt, epubFraction, type Place } from './position.ts';

const GAP = 48;

/** Where to go in a chapter. */
export type Target =
	{ offset: number } | { anchor: string } | { within: number } | { end: true } | { start: true };

/** The reader's own typography. Colours come from the page around the frame. */
const BASE = `
	html, body { height: 100% !important; margin: 0 !important; padding: 0 !important;
		overflow: hidden !important; background: var(--paper) !important; }
	body { color: var(--text); font-family: Georgia, 'Times New Roman', serif; line-height: 1.55; }
	/* Lines much longer than this are tiring to follow. */
	reader-view { display: block; position: absolute; inset: 1rem max(1.25rem, 50% - 20rem);
		overflow: hidden; }
	reader-page { display: block; height: 100%; width: var(--width); column-width: var(--width);
		column-gap: ${GAP}px; column-fill: auto; overflow-wrap: break-word; }
	img { max-width: 100% !important; max-height: var(--height) !important; height: auto;
		object-fit: contain; break-inside: avoid; }
	pre { white-space: pre-wrap; }
	table { border-collapse: collapse; }
	td, th { border: 1px solid; padding: 0.25rem 0.5rem; }
	h1, h2, h3, h4 { line-height: 1.25; break-after: avoid; }
	a[data-path] { color: var(--link); text-decoration: underline; cursor: pointer; }
	:focus-visible { outline: 2px solid var(--link); }
`;

export class EpubView {
	chapter = $state(0);
	page = $state(0);
	pages = $state(1);
	loading = $state(true);
	error = $state('');

	#frame: HTMLIFrameElement;
	#book: Book;
	#edition: string;
	#holder!: HTMLElement;
	// Nothing on screen follows this cache.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#styles = new Map<string, string[]>();
	/** The character that begins the page, which outlasts a change of size. */
	#offset = 0;
	#turn = 0;
	#onmove: (place: Place) => void;

	constructor(
		frame: HTMLIFrameElement,
		book: Book,
		edition: string,
		onmove: (place: Place) => void
	) {
		this.#frame = frame;
		this.#book = book;
		this.#edition = edition;
		this.#onmove = onmove;
		const view = this.#document.createElement('reader-view');
		this.#holder = this.#document.createElement('reader-page');
		view.append(this.#holder);
		this.#document.body.append(view);
		// A link focused on another page scrolls the view; follow it there.
		view.addEventListener('focusin', (event) => {
			view.scrollLeft = 0;
			this.#show(this.#pageOfNode(event.target as Node));
		});
	}

	get #document(): Document {
		return this.#frame.contentDocument!;
	}

	get #sizes(): number[] {
		return this.#book.chapters.map((c) => c.size);
	}

	/** How much is read once this page has been. */
	get fraction(): number {
		return epubFraction(this.#sizes, this.chapter, (this.page + 1) / this.pages);
	}

	/** Whether this page is at or past a marked place. One that isn't there is the chapter's top. */
	reached(anchor: string): boolean {
		const element = this.#document.getElementById(anchor);
		return !element || this.#pageOfNode(element) <= this.page;
	}

	/** Takes up the chosen size and colours. */
	style(size: number, colours: Record<string, string>) {
		const root = this.#document.documentElement;
		for (const [name, value] of Object.entries(colours)) root.style.setProperty(name, value);
		root.style.fontSize = `${size}%`;
		this.layout();
	}

	/** Cuts the chapter into pages again, staying at the same words. */
	layout() {
		if (this.loading) return;
		this.#measure();
		this.#show(this.#pageOfOffset(this.#offset));
	}

	async goTo(chapter: number, target: Target, moved = false) {
		const turn = ++this.#turn;
		this.loading = true;
		this.error = '';
		const at = Math.min(Math.max(chapter, 0), this.#book.chapters.length - 1);
		const path = this.#book.chapters[at]!.path;
		try {
			const source = parseChapter(await this.#text(path));
			const { files, inline } = stylesOf(source, path);
			const rules = await Promise.all(files.map((file) => this.#rules(file)));
			if (turn !== this.#turn) return;
			const Sheet = (this.#frame.contentWindow as Window & typeof globalThis).CSSStyleSheet;
			const theirs = new Sheet();
			for (const rule of [...rules.flat(), ...inline.flatMap(safeRules)]) {
				try {
					theirs.insertRule(rule, theirs.cssRules.length);
				} catch {
					/* a selector this browser doesn't know */
				}
			}
			const ours = new Sheet();
			ours.replaceSync(BASE);
			this.#document.adoptedStyleSheets = [theirs, ours];
			this.#holder.style.transform = '';
			this.#holder.replaceChildren(
				rebuild(source, this.#document, {
					chapter: path,
					image: (name) => this.#address(name)
				})
			);
			this.chapter = at;
			this.#measure();
			await this.#pictures();
			if (turn !== this.#turn) return;
			this.loading = false;
			this.#measure();
			let page = 0;
			if ('end' in target) page = this.pages - 1;
			else if ('within' in target) page = Math.floor(target.within * this.pages);
			else if ('offset' in target) page = this.#pageOfOffset(target.offset);
			else if ('anchor' in target && target.anchor) {
				const element = this.#document.getElementById(target.anchor);
				if (element) page = this.#pageOfNode(element);
			}
			this.#show(page);
			// Where the person asked to be is kept exactly, so that it does not creep.
			this.#offset = 'offset' in target ? target.offset : this.#offsetOfPage(this.page);
			if (moved) this.#report();
		} catch (error) {
			if (turn !== this.#turn) return;
			this.loading = false;
			this.#holder.replaceChildren();
			this.error = error instanceof Error ? error.message : 'This part could not be opened.';
		}
	}

	next() {
		if (this.loading) return;
		if (this.page < this.pages - 1) this.#turnTo(this.page + 1);
		else if (this.chapter < this.#book.chapters.length - 1) {
			void this.goTo(this.chapter + 1, { start: true }, true);
		} else this.#report();
	}

	previous() {
		if (this.loading) return;
		if (this.page > 0) this.#turnTo(this.page - 1);
		else if (this.chapter > 0) void this.goTo(this.chapter - 1, { end: true }, true);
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

	#turnTo(page: number) {
		this.#show(page);
		this.#offset = this.#offsetOfPage(this.page);
		this.#report();
	}

	#report() {
		this.#onmove({ location: `${this.chapter}:${this.#offset}`, fraction: this.fraction });
	}

	#address(path: string): string {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const query = new URLSearchParams({ path });
		return `${location.origin}/api/v1/editions/${this.#edition}/book/resource?${query}`;
	}

	async #text(path: string): Promise<string> {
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
			rules = safeRules(await this.#text(path).catch(() => ''));
			this.#styles.set(path, rules);
		}
		return rules;
	}

	/** Pages can only be counted once the pictures have their size. */
	async #pictures() {
		const loaded = Array.from(this.#holder.querySelectorAll('img'), (image) =>
			image.decode().catch(() => undefined)
		);
		await Promise.race([Promise.all(loaded), new Promise((done) => setTimeout(done, 5000))]);
	}

	#size(): { width: number; height: number } {
		const view = this.#holder.parentElement!;
		return { width: view.clientWidth, height: view.clientHeight };
	}

	#measure() {
		const { width, height } = this.#size();
		const root = this.#document.documentElement;
		root.style.setProperty('--width', `${width}px`);
		root.style.setProperty('--height', `${height}px`);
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

	#texts(): { node: Text; start: number }[] {
		const walker = this.#document.createTreeWalker(this.#holder, NodeFilter.SHOW_TEXT);
		const texts = [];
		let start = 0;
		for (let node = walker.nextNode(); node; node = walker.nextNode()) {
			texts.push({ node: node as Text, start });
			start += (node as Text).length;
		}
		return texts;
	}

	/** The page a character is on, or of the next one that takes up space. */
	#columnAt(texts: { node: Text; start: number }[], offset: number): number {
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
				if (rect?.width) return this.#column(rect);
			}
			at = 0;
		}
		return this.pages;
	}

	#pageOfOffset(offset: number): number {
		const texts = this.#texts();
		const last = texts.at(-1);
		if (!last) return 0;
		return this.#columnAt(texts, Math.min(offset, last.start + last.node.length - 1));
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
}
