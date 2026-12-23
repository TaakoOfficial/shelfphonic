<script lang="ts">
	import Gate from '#lib/components/Gate.svelte';
	import '../app.css';
	let { data, children } = $props();
</script>

<svelte:window ononline={() => data.unreachable && location.reload()} />

{#if data.unreachable}
	<Gate
		title="Can't reach your server"
		intro="Check your connection, and that the server is running. This page tries again when your connection returns."
	>
		<button class="button button-main" onclick={() => location.reload()}>Try again</button>
	</Gate>
{:else}
	{@render children()}
{/if}
