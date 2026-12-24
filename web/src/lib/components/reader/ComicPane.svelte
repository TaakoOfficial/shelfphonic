<script lang="ts">
	import type { Book } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { gestures } from '#lib/reader/gestures.ts';
	import { parsePage, spreadAt } from '#lib/reader/position.ts';
	import { settings } from '#lib/reader/settings.svelte.ts';
	import type { ViewProps } from '#lib/reader/view.ts';

	let {
		book,
		edition,
		start,
		status = $bindable(),
		rightToLeft,
		onmove,
		onturn
	}: ViewProps & { book: Book; rightToLeft: boolean } = $props();

	// svelte-ignore state_referenced_locally
	let page = $state(parsePage(start, book.pages));
	let failed = $state(false);
	let stage = $state<HTMLDivElement>();
	const shown = $derived(spreadAt(page, book.pages, settings.double));
	const address = (n: number) => `/api/v1/editions/${edition}/book/pages/${n}`;

	function go(to: number, moved = true) {
		const spread = spreadAt(parsePage(String(to), book.pages), book.pages, settings.double);
		if (spread[0] === shown[0] && !moved) return;
		failed = false;
		page = spread[0]!;
		stage?.scrollTo(0, 0);
		const last = spread.at(-1)!;
		if (moved) onmove({ location: String(page), fraction: last / book.pages });
	}
	export const next = () => go(Math.min(shown.at(-1)! + 1, book.pages));
	export const previous = () => go(shown[0]! - 1);
	export const seek = (value: number) => go(value);
	export const restore = (location: string) => go(parsePage(location, book.pages), false);

	$effect(() => {
		const label =
			shown.length > 1
				? `Pages ${shown[0]}–${shown[1]} of ${book.pages}`
				: `Page ${shown[0]} of ${book.pages}`;
		status = { label, value: shown[0]!, min: 1, max: book.pages, contents: [] };
		// The next pages are wanted soon.
		for (let n = shown.at(-1)! + 1; n <= Math.min(shown.at(-1)! + 2, book.pages); n++) {
			new Image().src = address(n);
		}
	});

	$effect(() => (stage ? gestures(stage, onturn) : undefined));
</script>

<div bind:this={stage} class="h-full overflow-auto">
	{#if failed}
		<div class="mx-auto max-w-md p-6">
			<Notice>
				This page couldn't be loaded. Check your connection, then turn the page again.
			</Notice>
		</div>
	{/if}
	<div
		class={[
			'flex min-h-full items-center justify-center',
			!settings.fitWidth && 'h-full',
			rightToLeft && 'flex-row-reverse'
		]}
	>
		{#each shown as n (n)}
			<img
				src={address(n)}
				alt="Page {n} of {book.pages}"
				draggable="false"
				onerror={() => (failed = true)}
				class={[
					'min-w-0 object-contain',
					settings.fitWidth ? 'h-auto' : 'max-h-full',
					shown.length > 1 ? 'max-w-1/2' : 'max-w-full',
					settings.fitWidth && (shown.length > 1 ? 'w-1/2' : 'w-full')
				]}
			/>
		{/each}
	</div>
</div>
