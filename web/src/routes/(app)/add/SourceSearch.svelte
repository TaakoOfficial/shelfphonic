<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { ExternalLink, Plus } from '@lucide/svelte';
	import { api, ok, type ContentProvider, type ContentResults } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		provider: ContentProvider;
		/** Where the book goes, or nothing where no library can take one. */
		library: string;
		/** Books of this source that are queued or have arrived, per library. */
		taken: Set<string>;
		/** A title to search for straight away, or nothing. */
		find: string;
	}
	let { provider, library, taken, find }: Props = $props();

	const byLabels = { any: 'Title or author', title: 'Title', author: 'Author’s family name' };
	let query = $state(untrack(() => find.slice(0, 200)));
	let by = $state<ContentProvider['search_by'][number] | undefined>(
		untrack(() => (find && provider.search_by.includes('title') ? 'title' : undefined))
	);
	let page = $state(0);
	let asked = $state('');
	let results = $state<ContentResults>();
	const searching = new Task();
	const adding = new Task();
	let failed = $state('');

	async function search(wanted: string, at: number) {
		results = undefined;
		adding.error = '';
		await searching.run(async () => {
			results = await ok(
				api.GET('/api/v1/content/providers/{id}/search', {
					params: {
						path: { id: provider.id },
						query: { q: wanted, by: by ?? provider.search_by[0], page: at }
					}
				})
			);
			asked = wanted;
			page = at;
		});
	}

	onMount(() => {
		if (query) void search(query, 0);
	});

	function submit(event: SubmitEvent) {
		event.preventDefault();
		void search(query.trim(), 0);
	}

	async function add(item: string) {
		failed = item;
		const body = { provider: provider.id, item_id: item, library_id: library };
		if (await adding.run(() => ok(api.POST('/api/v1/content/downloads', { body })))) {
			await invalidateAll();
		}
	}
</script>

<p class="mt-3 max-w-2xl text-soft">{provider.note}</p>

<form
	class="mt-4 flex max-w-2xl flex-wrap items-end gap-3"
	role="search"
	aria-label={provider.name}
	onsubmit={submit}
>
	{#if provider.search_by.length > 1}
		<label class="flex flex-col gap-1.5 font-medium">
			Search by
			<select class="field" bind:value={() => by ?? provider.search_by[0], (v) => (by = v)}>
				{#each provider.search_by as option (option)}
					<option value={option}>{byLabels[option]}</option>
				{/each}
			</select>
		</label>
	{/if}
	<label class="flex min-w-48 flex-1 flex-col gap-1.5 font-medium">
		Search {provider.name}
		<input
			type="search"
			class="field font-normal"
			bind:value={query}
			maxlength={200}
			autocomplete="off"
			placeholder="Leave empty for the newest"
		/>
	</label>
	<button class="button button-main" disabled={searching.busy}>Search</button>
</form>

<div aria-live="polite">
	{#if searching.busy}
		<p class="mt-4 text-soft">Asking {provider.name}…</p>
	{/if}
	{#if searching.error}<div class="mt-4"><Notice>{searching.error}</Notice></div>{/if}
	{#if results && results.items.length === 0}
		<p class="mt-4 text-soft">
			{asked ? `${provider.name} has nothing for “${asked}”.` : 'There is nothing to show.'}
		</p>
	{/if}
</div>

{#if results && results.items.length > 0}
	<ul class="mt-4" aria-label="Results">
		{#each results.items as item (item.id)}
			<li class="flex flex-wrap items-start gap-3 border-b border-line py-3">
				<div class="min-w-48 flex-1">
					<p class="font-medium">{item.title}</p>
					<p class="text-sm text-soft">
						{[item.authors.join(', '), item.language, item.detail].filter(Boolean).join(' · ')}
					</p>
					{#if item.page_url}
						<a
							class="link inline-flex items-center gap-1 text-sm"
							href={item.page_url}
							target="_blank"
							rel="noreferrer"
						>
							About it<span class="sr-only">: {item.title}, opens a new tab</span><ExternalLink
								size={13}
								aria-hidden="true"
							/>
						</a>
					{/if}
					{#if failed === item.id && adding.error}
						<div class="mt-2"><Notice>{adding.error}</Notice></div>
					{/if}
				</div>
				{#if taken.has(`${provider.id} ${item.id} ${library}`)}
					<span class="self-center text-sm text-soft">In the list below</span>
				{:else}
					<button
						class="button"
						disabled={!library || adding.busy}
						aria-label="Add {item.title}"
						onclick={() => add(item.id)}
					>
						<Plus size={16} aria-hidden="true" />{adding.busy && failed === item.id
							? 'Adding…'
							: 'Add'}
					</button>
				{/if}
			</li>
		{/each}
	</ul>
	{#if page > 0 || results.has_more}
		<div class="mt-4 flex items-center gap-3">
			<button
				class="button"
				disabled={page === 0 || searching.busy}
				onclick={() => search(asked, page - 1)}
			>
				Previous
			</button>
			<span class="text-sm text-soft">Page {page + 1}</span>
			<button
				class="button"
				disabled={!results.has_more || searching.busy}
				onclick={() => search(asked, page + 1)}
			>
				Next
			</button>
		</div>
	{/if}
{/if}
