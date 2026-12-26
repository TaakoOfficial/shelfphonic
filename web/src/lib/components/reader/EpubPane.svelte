<script lang="ts">
	import { onDestroy, untrack } from 'svelte';
	import type { Annotation, Book } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { EpubView, type Chosen, type Painted } from '#lib/reader/epub-view.svelte.ts';
	import { fonts } from '#lib/reader/fonts.svelte.ts';
	import { gestures } from '#lib/reader/gestures.ts';
	import { epubTarget } from '#lib/reader/position.ts';
	import { familyOf, settings, SPACINGS, type Theme } from '#lib/reader/settings.svelte.ts';
	import type { ViewProps } from '#lib/reader/view.ts';

	let {
		book,
		edition,
		start,
		status = $bindable(),
		onmove,
		onkey,
		onact,
		onturn,
		annotations,
		onchoose,
		onpick,
		onpainted,
		onshown,
		onplay,
		onwander
	}: ViewProps & {
		book: Book;
		annotations: Annotation[];
		/** The selection changed. */
		onchoose: (chosen: Chosen | null) => void;
		/** The person did something in the book's frame. */
		onact: () => void;
		/** A highlight in the text was pressed. */
		onpick: (id: string) => void;
		/** Which of the shown chapters' annotations are in them, and which can't be found. */
		onpainted: (result: Painted) => void;
		/** Another chapter is on screen, or the same one drawn again. */
		onshown: () => void;
		/** An element with narration was pressed. */
		onplay: (chapter: number, anchor: string) => void;
		/** The person moved through the book themselves. */
		onwander: () => void;
	} = $props();

	// Text and links must stay readable on every highlight colour.
	const COLOURS: Record<Theme, Record<string, string>> = {
		light: {
			'--paper': '#fcfcfa',
			'--text': '#1f2024',
			'--link': '#4a35b8',
			'--mark-yellow': '#ffe58a',
			'--mark-green': '#c2ecb8',
			'--mark-blue': '#c6e0ff',
			'--mark-pink': '#ffcfe0',
			'--narrated': '#d9d2ff'
		},
		sepia: {
			'--paper': '#f3ead6',
			'--text': '#3d2f1f',
			'--link': '#5a3008',
			'--mark-yellow': '#f5d873',
			'--mark-green': '#c3dea6',
			'--mark-blue': '#bfd6e8',
			'--mark-pink': '#efc3c4',
			'--narrated': '#dccb9e'
		},
		dark: {
			'--paper': '#12151d',
			'--text': '#e4e6ee',
			'--link': '#c3bbff',
			'--mark-yellow': '#4a3c00',
			'--mark-green': '#17401f',
			'--mark-blue': '#12365a',
			'--mark-pink': '#4f1c36',
			'--narrated': '#34296b'
		}
	};

	let frame = $state<HTMLIFrameElement>();
	let view = $state.raw<EpubView | null>(null);
	let tidy = () => {};

	export const next = () => view?.next();
	export const previous = () => view?.previous();
	export const nudge = (direction: 1 | -1) => view?.nudge(direction);
	export const seek = (value: number) => view?.seek(value / 1000);
	const sizes = () => book.chapters.map((c) => c.size);
	export function restore(location: string) {
		const { chapter, target } = epubTarget(location, sizes());
		void view?.goTo(chapter, target);
	}

	export const chapter = () => view?.chapter;
	/** The page, for reading along with. */
	export const stage = () => view;
	export const sentences = () => view?.sentences() ?? [];
	export const choose = (span: { start: number; end: number }) => view?.choose(span) ?? null;
	export const unchoose = () => view?.unchoose();
	export const bookmark = () => (view && !view.loading ? view.bookmark() : null);
	export const showing = (a: Annotation) => !!a.anchor && !!view?.showing(a.anchor);
	export const goToPlace = async (a: Annotation) =>
		a.anchor && view ? view.goToPlace(a.id, a.anchor) : 'failed';
	/** The name of the part of the book a chapter and place belong to. */
	export function headingAt(at: number): string {
		const heading = book.contents.findLast(
			(h) => h.chapter < at || (h.chapter === at && (!h.anchor || view?.reached(h.anchor)))
		);
		return (heading?.title ?? `Section ${at + 1}`).slice(0, 200);
	}

	function ready() {
		const element = frame!;
		const inside = element.contentDocument!;
		if (book.right_to_left) inside.documentElement.dir = 'rtl';
		const made = new EpubView(element, book, edition, onmove, (result) => onpainted(result));
		made.wandered = () => onwander();
		// What counts as reading. The frame's events don't reach the page around it.
		for (const type of ['pointerdown', 'keydown', 'wheel', 'touchstart', 'touchend']) {
			inside.addEventListener(type, () => onact(), { passive: true });
		}
		inside.addEventListener('keydown', (event) => {
			const link = (event.target as Element).closest<HTMLElement>('a[data-path]');
			if (link && event.key === 'Enter') follow(link);
			else onkey(event);
		});
		const follow = (link: HTMLElement) =>
			made.follow(link.dataset.path!, link.dataset.anchor ?? '');
		inside.addEventListener('click', (event) => {
			const target = event.target as Element;
			const link = target.closest<HTMLElement>('a[data-path]');
			if (link) return follow(link);
			const mark = target.closest<HTMLElement>('reader-mark');
			if (inside.getSelection()?.toString()) return;
			if (mark) return onpick(mark.dataset.id!);
			const clip = target.closest<HTMLElement>('[data-clip]');
			const chapter = clip?.closest<HTMLElement>('reader-page')?.dataset.chapter;
			if (clip && chapter) onplay(Number(chapter), clip.dataset.clip!);
		});
		inside.addEventListener('selectionchange', () => onchoose(made.selection()));
		// Taps and swipes turn pages; a scroll is moved by dragging it.
		const untouch = gestures(inside, (side) => {
			if (settings.flow === 'paged') onturn(side);
		});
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
			made.destroy();
		};
		view = made;
		// The look first, so that the chapter is built for the layout it will be shown in.
		made.style(look());
		const { chapter, target } = epubTarget(start, sizes());
		void made.goTo(chapter, target);
	}

	const look = () => ({
		size: settings.size,
		colours: COLOURS[settings.theme],
		spacing: SPACINGS[settings.spacing].height,
		margins: settings.margins,
		family: familyOf(settings.font).stack,
		flow: settings.flow
	});
	onDestroy(() => tidy());

	$effect(() => {
		const current = view;
		if (!current) return;
		const chosen = look();
		untrack(() => current.style(chosen));
	});

	$effect(() => {
		const current = view;
		const { stack, own } = familyOf(settings.font);
		if (!current || !own) return;
		const family = stack.split(',')[0]!.replaceAll("'", '');
		// Listed again after a change, so that a removed font is noticed.
		void fonts.list;
		untrack(() => {
			current
				.font(family, () => fonts.bytes(own))
				.then(
					() => (fonts.problem = ''),
					() => (fonts.problem = "Your font couldn't be loaded, so another is shown.")
				);
		});
	});

	$effect(() => {
		const current = view;
		if (!current || current.loading) return;
		// Drawn again for other text, or another list.
		void current.shown;
		const list = annotations;
		untrack(() => onpainted(current.paint(list)));
	});

	$effect(() => {
		if (!view || view.loading) return;
		void view.shown;
		void view.chapter;
		untrack(onshown);
	});

	$effect(() => {
		if (!view || view.loading) return;
		const here = view;
		void here.shown;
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
