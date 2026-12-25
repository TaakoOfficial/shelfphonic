<script lang="ts">
	/** Names and values, as many to a row as there is room for. */
	let { facts }: { facts: [string, string][] } = $props();
</script>

<dl class="facts">
	{#each facts as [name, value] (name)}
		<div class="min-w-0">
			<dt class="text-sm text-soft">{name}</dt>
			<dd class="break-words tabular-nums">{value}</dd>
		</div>
	{/each}
</dl>

<style>
	.facts {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 11rem), 1fr));
		gap: 0.75rem 1.5rem;
	}
</style>
