<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import Reader from '#lib/components/reader/Reader.svelte';

	let { data } = $props();
</script>

<svelte:head><title>{data.work.title} – {instance.name}</title></svelte:head>

{#key data.edition}
	<Reader
		work={data.work}
		book={data.book}
		edition={data.edition}
		start={data.start}
		known={data.known}
		mark={data.mark}
	/>
{/key}
