<script lang="ts">
	import { onDestroy, untrack } from 'svelte';
	import type { Book } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { EpubView } from '#lib/reader/epub-view.svelte.ts';
	import { gestures } from '#lib/reader/gestures.ts';
	import { epubTarget } from '#lib/reader/position.ts';
	import { settings, type Theme } from '#lib/reader/settings.svelte.ts';
	import type { ViewProps } from '#lib/reader/view.ts';

	let {
		book,
		edition,
		start,
		status = $bindable(),
		onmove,
		onkey,
		onturn
	}: ViewProps & { book: Book } = $props();

	const COLOURS: Record<Theme, Record<string, string>> = {
		light: { '--paper': '#fcfcfa', '--text': '#1f2024', '--link': '#4a35b8' },
		sepia: { '--paper': '#f3ead6', '--text': '#3d2f1f', '--link': '#6b3d10' },
		dark: { '--paper': '#12151d', '--text': '#d6d8e2', '--link': '#ada1ff' }
	};

	let frame = $state<HTMLIFrameElement>();
	let view = $state.raw<EpubView | null>(null);
	let tidy = () => {};

	export const next = () => view?.next();
	export const previous = () => view?.previous();
	export const seek = (value: number) => view?.seek(value / 1000);
	const sizes = () => book.chapters.map((c) => c.size);
	export function restore(location: string) {
		const { chapter, target } = epubTarget(location, sizes());
		void view?.goTo(chapter, target);
	}

	function ready() {
		const element = frame!;
		const inside = element.contentDocument!;
		if (book.right_to_left) inside.documentElement.dir = 'rtl';
		const made = new EpubView(element, book, edition, onmove);
		inside.addEventListener('keydown', (event) => {
			const link = (event.target as Element).closest<HTMLElement>('a[data-path]');
			if (link && event.key === 'Enter') follow(link);
			else onkey(event);
		});
		const follow = (link: HTMLElement) =>
			made.follow(link.dataset.path!, link.dataset.anchor ?? '');
		inside.addEventListener('click', (event) => {
			const link = (event.target as Element).closest<HTMLElement>('a[data-path]');
			if (link) follow(link);
		});
		const untouch = gestures(inside, onturn);
		let timer: ReturnType<typeof setTimeout> | undefined;
		const resized = new ResizeObserver(() => {
			clearTimeout(timer);
			timer = setTimeout(() => made.layout(), 100);
		});
		resized.observe(element);
		tidy = () => {
			untouch();
			resized.disconnect();
			clearTimeout(timer);
		};
		view = made;
		const { chapter, target } = epubTarget(start, sizes());
		void made.goTo(chapter, target);
	}
	onDestroy(() => tidy());

	$effect(() => {
		const current = view;
		if (!current) return;
		const size = settings.size;
		const colours = COLOURS[settings.theme];
		untrack(() => current.style(size, colours));
	});

	$effect(() => {
		if (!view || view.loading) return;
		const here = view;
		const heading = book.contents.findLast(
			(h) =>
				h.chapter < here.chapter ||
				(h.chapter === here.chapter && (!h.anchor || here.reached(h.anchor)))
		);
		const percent = `${Math.round(here.fraction * 100)}%`;
		status = {
			label: heading ? `${heading.title} · ${percent}` : percent,
			value: Math.round(here.fraction * 1000),
			min: 0,
			max: 1000,
			contents: (book.contents.length
				? book.contents
				: book.chapters.map((_, i) => ({
						title: `Section ${i + 1}`,
						chapter: i,
						depth: 0,
						anchor: null
					}))
			).map((h) => ({
				title: h.title,
				depth: h.depth,
				go: () => void here.goTo(h.chapter, h.anchor ? { anchor: h.anchor } : { start: true }, true)
			}))
		};
	});
</script>

<div class="relative h-full">
	<!-- Scripts in the frame can't run; this page lays the book out from outside. -->
	<iframe
		bind:this={frame}
		onload={ready}
		title="Text of the book"
		sandbox="allow-same-origin"
		srcdoc="<!doctype html><html><head><title>Text of the book</title></head><body></body></html>"
		class="h-full w-full border-0"
		data-page={view && !view.loading ? `${view.page + 1}/${view.pages}` : undefined}
	></iframe>
	{#if !view || view.loading}
		<p class="absolute inset-x-0 top-1/3 text-center text-soft" role="status">Opening…</p>
	{:else if view.error}
		<div class="absolute inset-x-4 top-1/3 mx-auto max-w-md"><Notice>{view.error}</Notice></div>
	{/if}
</div>
