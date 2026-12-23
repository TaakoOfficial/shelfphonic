<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { House } from '@lucide/svelte';

	interface Props {
		title: string;
		icon: typeof House;
		/** Where the whole list is. */
		href?: string;
		link?: string;
		children: Snippet;
	}
	let { title, icon: Icon, href, link, children }: Props = $props();
</script>

<section class="panel min-w-0 p-4 sm:p-5">
	<div class="mb-3 flex items-center gap-2.5">
		<Icon size={18} class="shrink-0 text-accent" aria-hidden="true" />
		<h2 class="font-semibold">{title}</h2>
		{#if href}<a {href} class="link ml-auto shrink-0 text-sm">{link}</a>{/if}
	</div>
	{@render children()}
</section>
