<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { ListFilter, ListMusic } from '@lucide/svelte';
	import { count } from '#lib/format.ts';
	import { summary } from '#lib/smart.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data } = $props();

	const groups = $derived(
		[
			{
				kind: 'playlist',
				title: 'Your playlists',
				empty: 'Only you see these. To make one, open a book and choose “Add to a list”.'
			},
			{
				kind: 'collection',
				title: 'Collections',
				empty: session.user?.can_edit
					? 'Everyone with the library sees these. To make one, open a book and choose “Add to a list”.'
					: 'None yet. People who can edit book details make these for everyone.'
			}
		].map((group) => ({ ...group, lists: data.lists.filter((l) => l.kind === group.kind) }))
	);
	const libraryName = (id: string) => data.libraries.find((l) => l.id === id)?.name;
</script>

<svelte:head><title>Lists – {instance.name}</title></svelte:head>
<div class="mb-6 flex flex-wrap items-center justify-between gap-3">
	<h1 class="title-page">Lists</h1>
	<a class="button" href="/notes">Notes and highlights</a>
</div>

{#each groups as group (group.kind)}
	<section class="mb-10" aria-labelledby="{group.kind}-heading">
		<h2 id="{group.kind}-heading" class="title-section">{group.title}</h2>
		{#if group.lists.length === 0}
			<p class="mt-2 max-w-lg text-soft">{group.empty}</p>
		{:else}
			<ul class="mt-2 grid grid-cols-[repeat(auto-fill,minmax(min(100%,19rem),1fr))] gap-x-8">
				{#each group.lists as list (list.id)}
					<li class="border-b border-line">
						<a href="/lists/{list.id}" class="group flex items-center gap-4 py-4">
							<ListMusic size={20} class="shrink-0 text-soft" aria-hidden="true" />
							<span class="min-w-0">
								<span class="font-serif font-semibold break-words group-hover:underline">
									{list.name}
								</span>
								<span class="block text-sm text-soft">
									{count(list.edition_ids.length, 'book')}{data.libraries.length > 1
										? `, ${libraryName(list.library_id)}`
										: ''}
								</span>
							</span>
						</a>
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/each}

<section class="mb-10" aria-labelledby="smart-heading">
	<div class="flex flex-wrap items-center justify-between gap-3">
		<h2 id="smart-heading" class="title-section">Smart collections</h2>
		<a class="button" href="/lists/smart/new">New smart collection</a>
	</div>
	{#if data.smart.length === 0}
		<p class="mt-2 max-w-lg text-soft">
			Save rules such as “unfinished audiobooks by one author”, and the books that match appear by
			themselves.
		</p>
	{:else}
		<ul class="mt-2 grid grid-cols-[repeat(auto-fill,minmax(min(100%,19rem),1fr))] gap-x-8">
			{#each data.smart as smart (smart.id)}
				<li class="border-b border-line">
					<a href="/lists/smart/{smart.id}" class="group flex items-center gap-4 py-4">
						<ListFilter size={20} class="shrink-0 text-soft" aria-hidden="true" />
						<span class="min-w-0">
							<span class="font-serif font-semibold break-words group-hover:underline">
								{smart.name}
							</span>
							<span class="line-clamp-2 text-sm break-words text-soft">{summary(smart.rules)}</span>
						</span>
					</a>
				</li>
			{/each}
		</ul>
	{/if}
</section>
