<script lang="ts">
	import { onDestroy, untrack } from 'svelte';
	import * as pdfjs from 'pdfjs-dist/legacy/build/pdf.mjs';
	import worker from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url';
	import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist';
	import Notice from '#lib/components/Notice.svelte';
	import { gestures } from '#lib/reader/gestures.ts';
	import { parsePage } from '#lib/reader/position.ts';
	import { settings } from '#lib/reader/settings.svelte.ts';
	import type { Heading, ViewProps } from '#lib/reader/view.ts';

	let { edition, start, status = $bindable(), onmove, onturn }: ViewProps = $props();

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
		canvas.dataset.page = String(number);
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
</style>
