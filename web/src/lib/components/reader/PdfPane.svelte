<script lang="ts">
	import { onDestroy, untrack } from 'svelte';
	import type { Annotation } from '#lib/api/client.ts';
	import * as pdfjs from 'pdfjs-dist/legacy/build/pdf.mjs';
	import worker from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url';
	import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist';
	import Notice from '#lib/components/Notice.svelte';
	import { gestures } from '#lib/reader/gestures.ts';
	import { parsePage } from '#lib/reader/position.ts';
	import { describe, locate, MOST_QUOTE, sentences, trimmed } from '#lib/reader/anchor.ts';
	import type { Chosen, Painted } from '#lib/reader/epub-view.svelte.ts';
	import { layerText, markSpan, pageText, rangeOf, spanOf, unmark } from '#lib/reader/pdf-text.ts';
	import { settings } from '#lib/reader/settings.svelte.ts';
	import type { Heading, ViewProps } from '#lib/reader/view.ts';

	let {
		edition,
		start,
		status = $bindable(),
		onmove,
		onturn,
		annotations,
		onchoose,
		onpick,
		onpainted
	}: ViewProps & {
		annotations: Annotation[];
		/** The selection changed. */
		onchoose: (chosen: Chosen | null) => void;
		/** A highlight on the page was pressed. */
		onpick: (id: string) => void;
		/** Which of this page's highlights are on it, and which can't be found. */
		onpainted: (result: Painted) => void;
	} = $props();

	pdfjs.GlobalWorkerOptions.workerSrc = worker;

	let pdf = $state.raw<PDFDocumentProxy | null>(null);
	let page = $state(1);
	let error = $state('');
	let contents = $state.raw<Heading[]>([]);
	let stage = $state<HTMLDivElement>();
	let canvas = $state<HTMLCanvasElement>();
	let text = $state<HTMLDivElement>();
	let size = $state({ width: 0, height: 0 });

	// The signed-in cookie goes with each request, and is renewed while the book is open.
	// The file is hostile: no WebAssembly, no forms, and pictures only up to a sensible size.
	// svelte-ignore state_referenced_locally
	const loading = pdfjs.getDocument({
		url: `/api/v1/editions/${edition}/book/file`,
		disableAutoFetch: true,
		disableStream: true,
		enableXfa: false,
		useWasm: false,
		// Where the decoders for scanned pictures are; see vite.config.ts.
		wasmUrl: import.meta.env.DEV ? '/node_modules/pdfjs-dist/wasm/' : '/pdfjs/',
		maxImageSize: 40_000_000
	});
	loading.promise.then(
		(document) => {
			pdf = document;
			page = parsePage(start, document.numPages);
			void outline(document);
		},
		(failure: Error) => {
			error =
				failure.name === 'PasswordException'
					? 'This PDF is locked with a password and can’t be opened here.'
					: 'This PDF could not be opened. It may be damaged, or your connection dropped.';
		}
	);
	onDestroy(() => void loading.destroy());

	type Entry = Awaited<ReturnType<PDFDocumentProxy['getOutline']>>[number];
	async function outline(document: PDFDocumentProxy) {
		const found: Heading[] = [];
		async function walk(entries: Entry[], depth: number) {
			for (const entry of entries) {
				if (found.length >= 500 || depth > 6) return;
				const dest =
					typeof entry.dest === 'string' ? await document.getDestination(entry.dest) : entry.dest;
				if (dest?.[0]) {
					const at = (await document.getPageIndex(dest[0])) + 1;
					found.push({ title: entry.title, depth, go: () => go(at) });
				}
				await walk(entry.items as Entry[], depth + 1);
			}
		}
		// A broken table of contents is no reason to fail.
		await walk((await document.getOutline()) ?? [], 0).catch(() => undefined);
		contents = found;
	}

	function go(to: number, moved = true) {
		if (!pdf) return;
		page = parsePage(String(to), pdf.numPages);
		stage?.scrollTo(0, 0);
		if (moved) onmove({ location: String(page), fraction: page / pdf.numPages });
	}
	export const next = () => go(page + 1);
	export const previous = () => go(page - 1);
	export const seek = (value: number) => go(value);
	export const restore = (location: string) => go(parsePage(location, pdf?.numPages ?? 1), false);

	$effect(() => {
		if (!pdf) return;
		status = {
			label: `Page ${page} of ${pdf.numPages}`,
			value: page,
			min: 1,
			max: pdf.numPages,
			contents
		};
	});

	/** The page whose words are laid out, or 0 while they aren't. */
	let laid = $state(0);
	/** Highlights found on another page than the one they were made on. */
	// Nothing on screen follows this.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	const moved = new Map<string, number>();

	/** The words selected, as a place on a page. */
	function place(start: number, end: number, tooLong = false): Chosen {
		const words = describe(layerText(text!).text, start, tooLong ? start : end);
		return { ...words, chapter: laid - 1, chapter_path: '', tooLong };
	}

	function selection(): Chosen | null {
		const selected = document.getSelection();
		if (!laid || !text || !selected || selected.isCollapsed || !selected.rangeCount) return null;
		const span = spanOf(text, selected.getRangeAt(0));
		const within = span && trimmed(layerText(text).text, span.start, span.end);
		if (!within) return null;
		return place(within.start, within.end, within.end - within.start > MOST_QUOTE);
	}

	export function choose(span: { start: number; end: number }): Chosen | null {
		const range = laid && text ? rangeOf(text, span) : null;
		if (!range) return null;
		const selected = document.getSelection()!;
		selected.removeAllRanges();
		selected.addRange(range);
		return place(span.start, span.end);
	}
	export const unchoose = () => document.getSelection()?.removeAllRanges();

	/** The sentences of this page, for choosing one without a pointer. */
	export function offered() {
		return laid && text ? sentences(layerText(text).text, 0) : [];
	}
	export { offered as sentences };

	/** Goes to the words of a highlight: on its page, or else on whichever page has them. */
	export async function goToPlace(a: Annotation): Promise<'shown' | 'missing' | 'failed'> {
		const file = pdf;
		if (!file || !a.anchor || !a.page) return 'failed';
		const first = Math.min(a.page, file.numPages);
		const pages = Array.from({ length: file.numPages }, (_, i) => i + 1).sort(
			(one, other) => Math.abs(one - first) - Math.abs(other - first)
		);
		const before = page;
		let failed = false;
		for (const number of pages) {
			let words: string;
			try {
				words = pageText((await (await file.getPage(number)).getTextContent()).items);
			} catch {
				failed = true;
				continue;
			}
			// The person has gone somewhere else meanwhile.
			if (page !== before) return 'shown';
			if (!locate(words, a.anchor)) continue;
			moved.set(a.id, number);
			// Already on screen, it isn't drawn again, so it is marked here.
			if (number === laid) onpainted(paint(annotations));
			else go(number);
			return 'shown';
		}
		return failed ? 'failed' : 'missing';
	}

	function paint(list: Annotation[]) {
		const result: Painted = { found: [], missing: [] };
		if (!laid || !text) return result;
		unmark(text);
		const words = layerText(text).text;
		for (const { id, page: on, anchor, colour, note } of list) {
			if (!anchor || (moved.get(id) ?? on) !== laid) continue;
			const span = locate(words, anchor);
			result[span ? 'found' : 'missing'].push(id);
			if (span) markSpan(text, span, { id, colour: colour!, ...(note && { noted: '' }) });
		}
		return result;
	}

	$effect(() => {
		if (!laid) return;
		const list = annotations;
		untrack(() => onpainted(paint(list)));
	});

	$effect(() => {
		const changed = () => onchoose(selection());
		document.addEventListener('selectionchange', changed);
		return () => document.removeEventListener('selectionchange', changed);
	});

	$effect(() => {
		const layer = text;
		if (!layer) return;
		const press = (event: Event) => {
			const mark = (event.target as Element).closest<HTMLElement>('reader-mark');
			if (mark && !document.getSelection()?.toString()) onpick(mark.dataset.id!);
		};
		layer.addEventListener('click', press);
		return () => layer.removeEventListener('click', press);
	});

	$effect(() => {
		if (!stage) return;
		const element = stage;
		const resized = new ResizeObserver(() => {
			size = { width: element.clientWidth, height: element.clientHeight };
		});
		resized.observe(element);
		const untouch = gestures(element, onturn);
		return () => {
			resized.disconnect();
			untouch();
		};
	});

	let task: RenderTask | undefined;
	let turn = 0;
	async function draw(document: PDFDocumentProxy, number: number, fitWidth: boolean) {
		const mine = ++turn;
		task?.cancel();
		laid = 0;
		const sheet = await document.getPage(number);
		if (mine !== turn || !canvas || !text) return;
		const natural = sheet.getViewport({ scale: 1 });
		const across = (size.width - 16) / natural.width;
		const scale = fitWidth ? across : Math.min(across, (size.height - 16) / natural.height);
		const viewport = sheet.getViewport({ scale: Math.max(scale, 0.1) });
		// Sharp on dense screens, without asking for more memory than a phone has.
		const density = Math.min(
			window.devicePixelRatio || 1,
			Math.sqrt(12_000_000 / (viewport.width * viewport.height))
		);
		canvas.width = Math.floor(viewport.width * density);
		canvas.height = Math.floor(viewport.height * density);
		for (const element of [canvas, canvas.parentElement!]) {
			element.style.width = `${Math.floor(viewport.width)}px`;
			element.style.height = `${Math.floor(viewport.height)}px`;
		}
		task = sheet.render({
			canvas,
			viewport,
			transform: density === 1 ? undefined : [density, 0, 0, density, 0, 0]
		});
		await task.promise;
		if (mine !== turn) return;
		// pdf.js owns what is inside this layer; Svelte renders nothing there.
		// eslint-disable-next-line svelte/no-dom-manipulating
		text.replaceChildren();
		text.style.setProperty('--total-scale-factor', String(viewport.scale));
		await new pdfjs.TextLayer({
			textContentSource: sheet.streamTextContent(),
			container: text,
			viewport
		}).render();
		if (mine !== turn) return;
		canvas.dataset.page = String(number);
		laid = number;
	}

	$effect(() => {
		const [document, number, fitWidth] = [pdf, page, settings.fitWidth];
		if (!document || !size.width) return;
		untrack(() => {
			draw(document, number, fitWidth).catch((failure: Error) => {
				if (failure.name !== 'RenderingCancelledException') {
					error = 'This page could not be shown.';
				}
			});
		});
	});
</script>

<div bind:this={stage} class="h-full overflow-auto">
	{#if error}
		<div class="mx-auto max-w-md p-6"><Notice>{error}</Notice></div>
	{:else if !pdf}
		<p class="pt-24 text-center text-soft" role="status">Opening…</p>
	{/if}
	<div class={['relative mx-auto my-2', !pdf && 'invisible']}>
		<canvas bind:this={canvas} aria-hidden="true"></canvas>
		<!-- The words, for selecting, searching and reading aloud. -->
		<div bind:this={text} class="text-layer"></div>
	</div>
</div>

<style>
	.text-layer {
		position: absolute;
		inset: 0;
		overflow: clip;
		line-height: 1;
		text-align: initial;
		transform-origin: 0 0;
		--min-font-size: 1;
		--text-scale-factor: calc(var(--total-scale-factor) * var(--min-font-size));
		--min-font-size-inv: calc(1 / var(--min-font-size));
	}
	.text-layer :global(:is(span, br)) {
		position: absolute;
		color: transparent;
		white-space: pre;
		transform-origin: 0 0;
		cursor: text;
	}
	.text-layer :global(span) {
		--font-height: 0;
		--scale-x: 1;
		--rotate: 0deg;
		font-size: calc(var(--text-scale-factor) * var(--font-height));
		transform: rotate(var(--rotate)) scaleX(var(--scale-x)) scale(var(--min-font-size-inv));
	}
	.text-layer :global(span.markedContent) {
		display: contents;
	}
	/* The drawn words show through. The page is white in every theme. */
	.text-layer :global(reader-mark) {
		cursor: pointer;
	}
	.text-layer :global(reader-mark[data-colour='yellow']) {
		background: rgb(242 207 60 / 0.45);
	}
	.text-layer :global(reader-mark[data-colour='green']) {
		background: rgb(108 194 92 / 0.4);
	}
	.text-layer :global(reader-mark[data-colour='blue']) {
		background: rgb(91 164 230 / 0.4);
	}
	.text-layer :global(reader-mark[data-colour='pink']) {
		background: rgb(232 122 164 / 0.4);
	}
	.text-layer :global(reader-mark[data-noted]) {
		border-bottom: 2px solid #5b4a00;
	}
</style>
