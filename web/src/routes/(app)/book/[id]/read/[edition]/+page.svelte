<script lang="ts">
	import Reader from '#lib/components/reader/Reader.svelte';

	let { data } = $props();
</script>

<svelte:head><title>{data.work.title} – Shelfphonic</title></svelte:head>

{#key data.edition}
	<Reader
		work={data.work}
		book={data.book}
		edition={data.edition}
		start={data.start}
		known={data.known}
	/>
{/key}
