<script lang="ts">
	import type { Cover } from '#lib/api/client.ts';
	import { clothColour } from '#lib/format.ts';

	interface Props {
		id: string;
		title: string;
		author?: string;
		cover?: Cover | null;
		large?: boolean;
		/** Where the picture is, for what isn't a book. */
		src?: string;
	}
	let { id, title, author = '', cover, large = false, src }: Props = $props();

	let failed = $state(false);
	const longestWord = $derived(Math.max(1, ...title.split(/\s+/).map((word) => word.length)));
</script>

<!-- Decorative: the title is always printed next to it. -->
{#if cover && !failed}
	<img
		src={src ?? `/api/v1/works/${id}/cover?size=${large ? 'large' : 'small'}&v=${cover.version}`}
		alt=""
		width={cover.width}
		height={cover.height}
		loading={large ? 'eager' : 'lazy'}
		decoding="async"
		class="h-full w-full object-cover"
		onerror={() => (failed = true)}
	/>
{:else}
	<div
		class="cloth flex h-full w-full flex-col justify-between p-[8%] pb-9 font-serif text-white"
		style:background-color={clothColour(title)}
		style:--longest={longestWord}
		aria-hidden="true"
	>
		<span class="title line-clamp-5 leading-snug font-semibold break-words">{title}</span>
		<span class="line-clamp-2 text-[0.75em] leading-snug">{author}</span>
	</div>
{/if}

<style>
	/* The hinge of a clothbound book. */
	.cloth {
		border-left: 0.5em solid rgb(0 0 0 / 0.22);
		container-type: inline-size;
	}
	/* Shrinks so that the longest word fits on one line. A letter is at most about 0.7em wide. */
	.title {
		font-size: clamp(0.6em, calc(145cqi / var(--longest)), 0.95em);
	}
</style>
