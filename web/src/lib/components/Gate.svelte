<script lang="ts">
	/** The frame around sign-in and first-run setup. */
	import type { Snippet } from 'svelte';
	interface Props {
		title: string;
		intro?: string;
		children: Snippet;
	}
	let { title, intro, children }: Props = $props();
</script>

<svelte:head><title>{title} – Shelfphonic</title></svelte:head>

<main class="mx-auto flex min-h-dvh w-full max-w-sm flex-col justify-center gap-6 px-5 py-10">
	<div class="flex items-center gap-3">
		<img src="/icon.svg" alt="" width="40" height="40" />
		<div>
			<p class="font-serif text-lg leading-tight font-semibold">Shelfphonic</p>
			<p class="text-sm text-soft">Your stories. Your server.</p>
		</div>
	</div>
	<div>
		<h1 class="title-page">{title}</h1>
		{#if intro}<p class="mt-2 text-soft">{intro}</p>{/if}
	</div>
	{@render children()}
</main>
