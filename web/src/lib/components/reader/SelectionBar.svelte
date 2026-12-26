<script lang="ts">
	/** What can be done with the words that are selected. */
	import { X } from '@lucide/svelte';
	import type { Colour } from '#lib/api/client.ts';
	import { MOST_QUOTE } from '#lib/reader/anchor.ts';
	import { COLOURS } from '#lib/reader/annotations.svelte.ts';

	interface Props {
		quote: string;
		tooLong: boolean;
		onhighlight: (colour: Colour, noting: boolean) => void;
		ondismiss: () => void;
	}
	let { quote, tooLong, onhighlight, ondismiss }: Props = $props();

	let first = $state<HTMLButtonElement>();
	export const focus = () => first?.focus();
</script>

<!-- Pressing here must not let go of the words that are selected. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
	role="group"
	aria-label="Selected text"
	onmousedown={(event) => event.preventDefault()}
	class="panel absolute inset-x-2 bottom-2 z-10 mx-auto flex max-w-md flex-wrap items-center justify-center gap-1 p-2"
>
	{#if tooLong}
		<p class="flex-1 text-sm">
			Select {MOST_QUOTE.toLocaleString()} characters or fewer to highlight them.
		</p>
	{:else}
		<p class="sr-only">{quote}</p>
		{#each COLOURS as [colour], i (colour)}
			{#if i === 0}
				<button
					bind:this={first}
					class="swatch"
					data-colour={colour}
					aria-label="Highlight {colour}"
					title="Highlight {colour}"
					onclick={() => onhighlight(colour, false)}
				></button>
			{:else}
				<button
					class="swatch"
					data-colour={colour}
					aria-label="Highlight {colour}"
					title="Highlight {colour}"
					onclick={() => onhighlight(colour, false)}
				></button>
			{/if}
		{/each}
		<button class="button" onclick={() => onhighlight('yellow', true)}>Add note</button>
	{/if}
	<button class="button" onclick={ondismiss} aria-label="Dismiss">
		<X size={18} aria-hidden="true" />
	</button>
</div>

<style>
	.swatch {
		width: 2.75rem;
		height: 2.75rem;
		border: 2px solid var(--line);
		border-radius: 9999px;
	}
	.swatch[data-colour='yellow'] {
		background: #f2cf3c;
	}
	.swatch[data-colour='green'] {
		background: #6cc25c;
	}
	.swatch[data-colour='blue'] {
		background: #5ba4e6;
	}
	.swatch[data-colour='pink'] {
		background: #e87aa4;
	}
</style>
