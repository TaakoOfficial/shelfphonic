<script lang="ts">
	import { onMount } from 'svelte';
	import {
		AArrowDown,
		AArrowUp,
		ArrowLeft,
		ChevronLeft,
		ChevronRight,
		List,
		Settings2,
		X
	} from '@lucide/svelte';
	import { api, ok, type Book, type WorkDetail } from '#lib/api/client.ts';
	import { outbox } from '#lib/outbox.ts';
	import { player } from '#lib/player.svelte.ts';
	import type { Place } from '#lib/reader/position.ts';
	import { settings, SIZES, type Theme } from '#lib/reader/settings.svelte.ts';
	import { EMPTY, type Status } from '#lib/reader/view.ts';
	import ComicPane from './ComicPane.svelte';
	import EpubPane from './EpubPane.svelte';

	interface Props {
		work: WorkDetail;
		book: Book;
		edition: string;
		start: string | undefined;
		/** When the server's place was made. */
		known: number;
	}
	let { work, book, edition, start, known }: Props = $props();

	/** After this long away, another device may have moved on. */
	const RECHECK_AFTER = 60_000;

	let status = $state.raw<Status>(EMPTY);
	let pane = $state<{
		next(): void;
		previous(): void;
		seek(value: number): void;
		restore(location: string): void;
	}>();
	let contents = $state<HTMLDialogElement>();
	let display = $state<HTMLDialogElement>();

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
		if (event.ctrlKey || event.metaKey || event.altKey || contents?.open || display?.open) return;
		const element = event.target as Element;
		if (element.closest('input, select, textarea')) return;
		// Space presses the button or follows the link it is on.
		if (event.key === ' ' && element.closest('button, a, [role="link"]')) return;
		const action = {
			ArrowRight: () => turn('right'),
			ArrowLeft: () => turn('left'),
			PageDown: () => pane?.next(),
			PageUp: () => pane?.previous(),
			' ': () => (event.shiftKey ? pane?.previous() : pane?.next()),
			Home: () => pane?.seek(status.min),
			End: () => pane?.seek(status.max)
		}[event.key];
		if (!action) return;
		event.preventDefault();
		action();
	}

	// svelte-ignore state_referenced_locally
	let latest = known;
	const moved = (place: Place) => void outbox.reached(edition, place);

	onMount(() => {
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
		return () => document.removeEventListener('visibilitychange', visibility);
	});

	const THEMES: [Theme, string][] = [
		['light', 'Light'],
		['sepia', 'Sepia'],
		['dark', 'Dark']
	];
</script>

<svelte:window onkeydown={key} />

<div class={['reader', { playing: player.work || player.error }]} data-paper={settings.theme}>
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
		<button class="tool" onclick={() => display?.showModal()} aria-label="Display settings">
			<Settings2 size={20} />
		</button>
	</header>

	<main id="content" class="relative min-h-0">
		{#if book.format === 'epub'}
			<EpubPane
				bind:this={pane}
				bind:status
				{book}
				{edition}
				{start}
				onmove={moved}
				onkey={key}
				onturn={turn}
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
					bind:this={pane}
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
	</main>

	<footer class="flex items-center gap-2 border-t border-line bg-panel px-1 py-1">
		<button
			class="tool"
			onclick={() => turn('left')}
			aria-label={leftwards ? 'Next page' : 'Previous page'}
		>
			<ChevronLeft size={22} />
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
			<p class="truncate text-center text-sm text-soft tabular-nums" aria-live="polite">
				{status.label}
			</p>
		</div>
		<button
			class="tool"
			onclick={() => turn('right')}
			aria-label={leftwards ? 'Previous page' : 'Next page'}
		>
			<ChevronRight size={22} />
		</button>
	</footer>
</div>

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
	.tool {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		flex: none;
		place-items: center;
		border-radius: 0.5rem;
		color: var(--soft);
	}
	.tool:hover {
		background: var(--raised);
		color: var(--ink);
	}
	.sheet {
		margin: auto;
		width: min(26rem, calc(100vw - 2rem));
		max-height: min(36rem, calc(100dvh - 2rem));
		overflow-y: auto;
		padding: 1rem;
		color: var(--ink);
	}
	.sheet::backdrop {
		background: rgb(0 0 0 / 0.55);
	}
</style>
