<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	let { data } = $props();
	let filter = $state('');
	const LIMIT = 600;
	const matches = $derived(
		data.authors.filter((a) => a.name.toLowerCase().includes(filter.trim().toLowerCase()))
	);
</script>

<svelte:head><title>Authors – {instance.name}</title></svelte:head>
<div class="mb-6 flex flex-wrap items-end justify-between gap-4">
	<h1 class="title-page">Authors</h1>
	{#if data.authors.length > 20}
		<input
			type="search"
			class="field max-w-xs"
			placeholder="Find an author"
			aria-label="Find an author"
			bind:value={filter}
		/>
	{/if}
</div>

{#if data.authors.length === 0}
	<p class="text-soft">No authors yet. They appear once books are scanned.</p>
{:else}
	<ul class="columns-[16rem] gap-x-10">
		{#each matches.slice(0, LIMIT) as author (author.id)}
			<li class="break-inside-avoid border-b border-line">
				<a
					href="/library?author={author.id}"
					class="flex justify-between gap-3 py-2.5 hover:underline"
				>
					<span>{author.name}</span>
					<span class="text-soft tabular-nums" aria-label="{author.work_count} books">
						{author.work_count}
					</span>
				</a>
			</li>
		{/each}
	</ul>
	{#if matches.length > LIMIT}
		<p class="mt-6 text-soft">
			Showing {LIMIT} of {matches.length.toLocaleString()}. Type a name to narrow the list.
		</p>
	{:else if matches.length === 0}
		<p class="text-soft">No author matches “{filter}”.</p>
	{/if}
{/if}
