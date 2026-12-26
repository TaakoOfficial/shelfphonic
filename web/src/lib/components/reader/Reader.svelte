<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import {
		AArrowDown,
		AArrowUp,
		ArrowLeft,
		ChevronDown,
		ChevronLeft,
		ChevronRight,
		ChevronUp,
		Headphones,
		List,
		NotebookPen,
		Settings2,
		X
	} from '@lucide/svelte';
	import {
		api,
		ok,
		type Annotation,
		type Book,
		type Colour,
		type WorkDetail
	} from '#lib/api/client.ts';
	import { outbox } from '#lib/outbox.ts';
	import { player } from '#lib/player.svelte.ts';
	import { Annotations } from '#lib/reader/annotations.svelte.ts';
	import { fonts } from '#lib/reader/fonts.svelte.ts';
	import { trackReading } from '#lib/reader/reading-time.ts';
	import type { Chosen } from '#lib/reader/epub-view.svelte.ts';
	import type { Place } from '#lib/reader/position.ts';
	import { settings, SIZES, type Theme } from '#lib/reader/settings.svelte.ts';
	import { EMPTY, type Status } from '#lib/reader/view.ts';
	import AnnotationList from './AnnotationList.svelte';
	import TextSettings from './TextSettings.svelte';
	import ComicPane from './ComicPane.svelte';
	import EpubPane from './EpubPane.svelte';
	import NarrationBar from './NarrationBar.svelte';
	import SelectionBar from './SelectionBar.svelte';

	interface Props {
		work: WorkDetail;
		book: Book;
		edition: string;
		start: string | undefined;
		/** When the server's place was made. */
		known: number;
		/** A highlight, note or bookmark to open at. */
		mark?: string | null;
	}
	let { work, book, edition, start, known, mark = null }: Props = $props();

	/** After this long away, another device may have moved on. */
	const RECHECK_AFTER = 60_000;

	let status = $state.raw<Status>(EMPTY);
	let screen = $state<HTMLDivElement>();
	let reading: ReturnType<typeof trackReading> | undefined;
	const act = () => reading?.act();
	let pane = $state<{
		next(): void;
		previous(): void;
		nudge?(direction: 1 | -1): void;
		seek(value: number): void;
		restore(location: string): void;
	}>();
	let text = $state<EpubPane>();
	/** The pane of a PDF, which also has words to mark. */
	let sheet = $state<
		Pick<EpubPane, 'sentences' | 'choose' | 'unchoose' | 'goToPlace'> | undefined
	>();
	const words = $derived(book.format === 'pdf' ? sheet : text);
	let contents = $state<HTMLDialogElement>();
	let display = $state<HTMLDialogElement>();
	let annotations = $state<AnnotationList>();
	let bar = $state<SelectionBar>();

	// svelte-ignore state_referenced_locally
	const paged = book.format !== 'epub';
	// svelte-ignore state_referenced_locally
	const picturesOnly = book.format === 'comic';
	const scrolling = $derived(book.format === 'epub' && settings.flow === 'scroll');
	// svelte-ignore state_referenced_locally
	const store = new Annotations(edition);
	let chosen = $state.raw<Chosen | null>(null);
	/** Reading along with the book's own narration. */
	// svelte-ignore state_referenced_locally
	const narrated = book.chapters.some((c) => c.narrated);
	let aloud = $state(false);
	let narration = $state<NarrationBar>();
	const missing = new SvelteSet<string>();
	let said = $state('');

	function painted({ found, missing: lost }: { found: string[]; missing: string[] }) {
		for (const id of found) missing.delete(id);
		for (const id of lost) missing.add(id);
	}

	/** A chosen passage as the server keeps it. */
	function anchorOf(place: Chosen) {
		const { chapter, chapter_path, start, end, quote, prefix, suffix } = place;
		const heading = text?.headingAt(chapter) ?? '';
		return { chapter, chapter_path, start, end, quote, prefix, suffix, heading };
	}

	async function highlight(colour: Colour, noting: boolean) {
		if (!chosen) return;
		const page = book.format === 'pdf' ? chosen.chapter + 1 : null;
		const saved = await store.add({ kind: 'highlight', colour, page, anchor: anchorOf(chosen) });
		if (!saved) return void annotations?.open();
		words?.unchoose();
		chosen = null;
		said = 'Highlighted.';
		if (noting) void annotations?.open(saved.id, true);
	}

	async function bookmark() {
		const here = text?.bookmark();
		await store.add(
			paged
				? { kind: 'bookmark', page: status.value }
				: { kind: 'bookmark', anchor: here ? anchorOf(here) : null }
		);
	}

	const marked = (a: Annotation) =>
		paged ? a.page === status.value : !!a.anchor && !!text?.showing(a);

	async function jump(a: Annotation): Promise<string | null> {
		if (a.page && !a.anchor) {
			if (a.page > status.max) return 'This page is no longer in the book.';
			pane?.seek(a.page);
			return null;
		}
		const result = (await words?.goToPlace(a)) ?? 'failed';
		if (result === 'shown') return null;
		if (result === 'missing') return "This passage can't be found in the book as it is now.";
		return "The whole book couldn't be looked through. Check your connection and try again.";
	}

	async function choose(span: { start: number; end: number }) {
		chosen = words?.choose(span) ?? null;
		await tick();
		bar?.focus();
	}

	function dismiss() {
		words?.unchoose();
		chosen = null;
	}

	// svelte-ignore state_referenced_locally
	let rightToLeft = $state(
		(localStorage.getItem(`reader:rtl:${edition}`) ?? String(book.right_to_left)) === 'true'
	);
	const leftwards = $derived(book.format === 'pdf' ? false : rightToLeft);
	function direction(value: boolean) {
		rightToLeft = value;
		localStorage.setItem(`reader:rtl:${edition}`, String(value));
	}

	function turn(side: 'left' | 'right') {
		if ((side === 'right') !== leftwards) pane?.next();
		else pane?.previous();
	}

	function key(event: KeyboardEvent) {
		act();
		if (event.ctrlKey || event.metaKey || event.altKey || document.querySelector('dialog[open]')) {
			return;
		}
		if (event.key === 'Escape' && chosen) return dismiss();
		// Shift and an arrow stretches a selection.
		if (event.shiftKey && event.key.startsWith('Arrow')) return;
		const element = event.target as Element;
		if (element.closest('input, select, textarea')) return;
		// Space presses the button or follows the link it is on.
		if (event.key === ' ' && element.closest('button, a, [role="link"]')) return;
		const lines: Record<string, () => void> = scrolling
			? {
					ArrowDown: () => pane?.nudge?.(1),
					ArrowUp: () => pane?.nudge?.(-1)
				}
			: {};
		const actions: Record<string, () => void> = {
			...lines,
			ArrowRight: () => turn('right'),
			ArrowLeft: () => turn('left'),
			PageDown: () => pane?.next(),
			PageUp: () => pane?.previous(),
			' ': () => (event.shiftKey ? pane?.previous() : pane?.next()),
			Home: () => pane?.seek(status.min),
			End: () => pane?.seek(status.max)
		};
		const action = actions[event.key];
		if (!action) return;
		event.preventDefault();
		action();
	}

	// Opened from the list of everything: go there once the book and the list are up.
	// svelte-ignore state_referenced_locally
	let wanted = mark;
	$effect(() => {
		if (!wanted || !store.loaded || !status.label) return;
		const a = store.list.find((one) => one.id === wanted);
		wanted = null;
		if (!a) return;
		void jump(a).then((why) => {
			if (!why) return;
			missing.add(a.id);
			void annotations?.open(a.id);
		});
	});

	// svelte-ignore state_referenced_locally
	let latest = known;
	const moved = (place: Place) => void outbox.reached(edition, place);

	onMount(() => {
		reading = trackReading(edition);
		// Added here rather than in the markup: they only listen, and make nothing pressable.
		const actions = ['pointerdown', 'wheel', 'touchstart', 'touchend'] as const;
		for (const type of actions) screen?.addEventListener(type, act, { passive: true });
		outbox.onRead = (id, saved) => {
			if (id === edition) latest = saved.updated_at;
		};
		let left = 0;
		async function visibility() {
			if (document.visibilityState === 'hidden') {
				left = Date.now();
				return;
			}
			if (!left || Date.now() - left < RECHECK_AFTER) return;
			await outbox.flush();
			const params = { path: { id: edition } };
			const saved = await ok(api.GET('/api/v1/editions/{id}/reading', { params })).catch(
				() => null
			);
			if (saved && saved.updated_at > latest && !outbox.unsentPlace(edition)) {
				latest = saved.updated_at;
				pane?.restore(saved.location);
			}
		}
		document.addEventListener('visibilitychange', visibility);
		const unfollow = store.follow();
		void store.load();
		if (book.format === 'epub') void fonts.load();
		const gone = () => (store.offline = fonts.offline = true);
		const back = () => {
			void store.load();
			if (book.format === 'epub') void fonts.load();
		};
		window.addEventListener('offline', gone);
		window.addEventListener('online', back);
		return () => {
			unfollow();
			for (const type of actions) screen?.removeEventListener(type, act);
			reading?.end();
			document.removeEventListener('visibilitychange', visibility);
			window.removeEventListener('offline', gone);
			window.removeEventListener('online', back);
		};
	});

	const THEMES: [Theme, string][] = [
		['light', 'Light'],
		['sepia', 'Sepia'],
		['dark', 'Dark']
	];
</script>

<svelte:window onkeydown={key} />

<div
	bind:this={screen}
	class={['reader', { playing: player.work || player.error }]}
	data-paper={settings.theme}
>
	<header class="flex items-center gap-1 border-b border-line bg-panel px-1 py-1">
		<a href="/book/{work.id}" class="tool" aria-label="Back to the book" title="Back to the book">
			<ArrowLeft size={20} />
		</a>
		<h1 class="min-w-0 flex-1 truncate font-serif font-semibold">{work.title}</h1>
		{#if status.contents.length > 0}
			<button class="tool" onclick={() => contents?.showModal()} aria-label="Contents">
				<List size={20} />
			</button>
		{/if}
		{#if narrated}
			<button
				class="tool"
				onclick={() => (aloud = !aloud)}
				aria-label="Read along"
				aria-pressed={aloud}
				title="Read along"
			>
				<Headphones size={20} />
			</button>
		{/if}
		<button
			class="tool"
			onclick={() => annotations?.open()}
			aria-label={picturesOnly ? 'Bookmarks' : 'Notes and highlights'}
		>
			<NotebookPen size={20} />
		</button>
		<button class="tool" onclick={() => display?.showModal()} aria-label="Display settings">
			<Settings2 size={20} />
		</button>
	</header>

	<main id="content" class="relative min-h-0">
		{#if book.format === 'epub'}
			<EpubPane
				bind:this={
					() => text,
					(made) => {
						text = made;
						pane = made;
					}
				}
				annotations={store.list}
				onchoose={(now) => (chosen = now)}
				onpick={(id) => void annotations?.open(id)}
				onpainted={painted}
				bind:status
				{book}
				{edition}
				{start}
				onmove={moved}
				onkey={key}
				onturn={turn}
				onact={act}
				onshown={() => narration?.shown()}
				onplay={(chapter, anchor) => narration?.playFrom(chapter, anchor)}
				onwander={() => narration?.wandered()}
			/>
		{:else if book.format === 'comic'}
			<ComicPane
				bind:this={pane}
				bind:status
				{book}
				{edition}
				{start}
				{rightToLeft}
				onmove={moved}
				onkey={key}
				onturn={turn}
			/>
		{:else}
			<!-- The PDF engine is large, and only fetched for a PDF. -->
			{#await import('./PdfPane.svelte') then { default: PdfPane }}
				<PdfPane
					bind:this={
						() => sheet,
						(made) => {
							sheet = made;
							pane = made;
						}
					}
					annotations={store.list}
					onchoose={(now) => (chosen = now)}
					onpick={(id) => void annotations?.open(id)}
					onpainted={painted}
					bind:status
					{edition}
					{start}
					onmove={moved}
					onkey={key}
					onturn={turn}
				/>
			{:catch}
				<p class="pt-24 text-center text-soft" role="alert">
					The PDF reader couldn't be loaded. Check your connection and reload the page.
				</p>
			{/await}
		{/if}
		{#if chosen}
			<SelectionBar
				bind:this={bar}
				quote={chosen.quote}
				tooLong={chosen.tooLong}
				onhighlight={highlight}
				ondismiss={dismiss}
			/>
		{/if}
		<p class="sr-only" role="status">{said}</p>
	</main>

	<div>
		{#if aloud}
			<NarrationBar
				bind:this={narration}
				{book}
				{edition}
				title={work.title}
				stage={() => text?.stage() ?? null}
				onmove={moved}
				onclose={() => (aloud = false)}
			/>
		{/if}
		<footer class="flex items-center gap-2 border-t border-line bg-panel px-1 py-1">
			<button
				class="tool"
				onclick={() => turn('left')}
				aria-label={scrolling
					? leftwards
						? 'Scroll down'
						: 'Scroll up'
					: leftwards
						? 'Next page'
						: 'Previous page'}
			>
				{#if scrolling}<ChevronUp size={22} />{:else}<ChevronLeft size={22} />{/if}
			</button>
			<div class="min-w-0 flex-1">
				<input
					type="range"
					class="block w-full accent-accent"
					dir={leftwards ? 'rtl' : 'ltr'}
					aria-label="Place in the book"
					aria-valuetext={status.label}
					min={status.min}
					max={status.max}
					value={status.value}
					onchange={(event) => pane?.seek(Number(event.currentTarget.value))}
				/>
				<p
					class="truncate text-center text-sm text-soft tabular-nums"
					aria-live={aloud ? 'off' : 'polite'}
				>
					{status.label}
				</p>
			</div>
			<button
				class="tool"
				onclick={() => turn('right')}
				aria-label={scrolling
					? leftwards
						? 'Scroll up'
						: 'Scroll down'
					: leftwards
						? 'Previous page'
						: 'Next page'}
			>
				{#if scrolling}<ChevronDown size={22} />{:else}<ChevronRight size={22} />{/if}
			</button>
		</footer>
	</div>
</div>

<AnnotationList
	bind:this={annotations}
	{edition}
	{store}
	paged={picturesOnly}
	{missing}
	{marked}
	onbookmark={bookmark}
	onjump={jump}
	sentences={() => words?.sentences() ?? []}
	onsentence={choose}
/>

<dialog bind:this={contents} aria-labelledby="contents-title" class="panel sheet">
	<div class="mb-2 flex items-center justify-between gap-4">
		<h2 id="contents-title" class="title-section">Contents</h2>
		<button class="tool" onclick={() => contents?.close()} aria-label="Close contents">
			<X size={20} />
		</button>
	</div>
	<ol>
		{#each status.contents as heading, i (i)}
			<li style:padding-left="{heading.depth}rem">
				<button
					class="w-full rounded-lg px-2 py-2.5 text-left hover:bg-raised"
					onclick={() => {
						contents?.close();
						heading.go();
					}}
				>
					{heading.title}
				</button>
			</li>
		{/each}
	</ol>
</dialog>

<dialog bind:this={display} aria-labelledby="display-title" class="panel sheet">
	<div class="mb-4 flex items-center justify-between gap-4">
		<h2 id="display-title" class="title-section">Display</h2>
		<button class="tool" onclick={() => display?.close()} aria-label="Close display settings">
			<X size={20} />
		</button>
	</div>
	<fieldset>
		<legend class="mb-1.5 text-sm text-soft">Background</legend>
		<div class="flex gap-2">
			{#each THEMES as [value, label] (value)}
				<label class={['button', settings.theme === value && 'button-main']}>
					<input
						type="radio"
						class="sr-only"
						name="theme"
						{value}
						checked={settings.theme === value}
						onchange={() => settings.set('theme', value)}
					/>
					{label}
				</label>
			{/each}
		</div>
	</fieldset>
	{#if book.format === 'epub'}
		<div class="mt-4 flex items-center gap-3">
			<span class="mr-auto">Text size</span>
			<button
				class="button"
				onclick={() => settings.set('size', settings.size - SIZES.step)}
				disabled={settings.size <= SIZES.smallest}
				aria-label="Smaller text"
			>
				<AArrowDown size={20} aria-hidden="true" />
			</button>
			<span class="w-12 text-center tabular-nums" role="status">{settings.size}%</span>
			<button
				class="button"
				onclick={() => settings.set('size', settings.size + SIZES.step)}
				disabled={settings.size >= SIZES.largest}
				aria-label="Larger text"
			>
				<AArrowUp size={20} aria-hidden="true" />
			</button>
		</div>
		<TextSettings />
	{:else}
		<label class="mt-4 flex min-h-11 items-center gap-3">
			<input
				type="checkbox"
				class="size-4 accent-accent"
				checked={settings.fitWidth}
				onchange={(e) => settings.set('fitWidth', e.currentTarget.checked)}
			/>
			Fill the width, and scroll down the page
		</label>
	{/if}
	{#if book.format === 'comic'}
		<label class="flex min-h-11 items-center gap-3">
			<input
				type="checkbox"
				class="size-4 accent-accent"
				checked={settings.double}
				onchange={(e) => settings.set('double', e.currentTarget.checked)}
			/>
			Two pages side by side
		</label>
		<label class="flex min-h-11 items-center gap-3">
			<input
				type="checkbox"
				class="size-4 accent-accent"
				checked={rightToLeft}
				onchange={(e) => direction(e.currentTarget.checked)}
			/>
			Read right to left
		</label>
	{/if}
</dialog>

<style>
	/* The reader never scrolls the page, so the room kept for a scrollbar would only show as a gap. */
	:global(html:has(.reader)) {
		scrollbar-gutter: auto;
	}
	.reader {
		position: fixed;
		z-index: 5;
		inset: 0;
		display: grid;
		grid-template-rows: auto minmax(0, 1fr) auto;
		background: var(--ground);
		padding-bottom: env(safe-area-inset-bottom);
	}
	/* Leaves the audiobook player in reach. */
	.playing {
		bottom: 13rem;
	}
	@media (min-width: 48rem) {
		.playing {
			bottom: 8rem;
		}
	}
	main {
		background: var(--surface);
	}
	[data-paper='light'] {
		--surface: #fcfcfa;
	}
	[data-paper='sepia'] {
		--surface: #f3ead6;
	}
	[data-paper='dark'] {
		--surface: #12151d;
	}
	[data-paper='light'] main p[role] {
		color: #565b6d;
	}
	[data-paper='sepia'] main p[role] {
		color: #5c4a33;
	}
	[data-paper='dark'] main p[role] {
		color: #acb0c0;
	}
	:global(.tool) {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		flex: none;
		place-items: center;
		border-radius: 0.5rem;
		color: var(--soft);
	}
	:global(.tool:hover) {
		background: var(--raised);
		color: var(--ink);
	}
	:global(.sheet) {
		margin: auto;
		width: min(26rem, calc(100vw - 2rem));
		max-height: min(36rem, calc(100dvh - 2rem));
		overflow-y: auto;
		padding: 1rem;
		color: var(--ink);
	}
	:global(.sheet::backdrop) {
		background: rgb(0 0 0 / 0.55);
	}
</style>
