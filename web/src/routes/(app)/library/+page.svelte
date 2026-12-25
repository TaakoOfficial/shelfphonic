<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import Shelf from '#lib/components/Shelf.svelte';
	import { count } from '#lib/format.ts';
	import { picked } from '#lib/matching.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data } = $props();
	let picking = $state(picked.size > 0);
	function stopPicking() {
		picking = false;
		picked.clear();
	}
	const query = $derived(data.query);
	const pages = $derived(Math.ceil(data.works.total / data.works.page_size));
	const sort = $derived(
		`${query.sort ?? (query.q ? 'relevance' : 'title')}:${query.order ?? 'asc'}`
	);

	function address(changes: Record<string, string>): string {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- built, read once and dropped
		const params = new URLSearchParams(page.url.search);
		for (const [key, value] of Object.entries(changes)) {
			if (value) params.set(key, value);
			else params.delete(key);
		}
		if (!('page' in changes)) params.delete('page');
		const text = params.toString();
		return text ? `/library?${text}` : '/library';
	}
	const change = (changes: Record<string, string>) => goto(address(changes), { reset: false });
</script>

<svelte:head><title>{data.heading} – {instance.name}</title></svelte:head>

<div class="mb-6 flex flex-wrap items-end justify-between gap-4">
	<div>
		<h1 class="title-page">{data.heading}</h1>
		<p class="mt-1 text-soft" role="status">
			{count(data.works.total, 'book')}{data.works.close_matches
				? ', including similar spellings'
				: ''}
		</p>
	</div>
	<div class="flex flex-wrap gap-3">
		{#if session.user?.can_add_books}
			<!-- The top bar has no room for this on a phone. -->
			<a class="button min-[30.0625rem]:hidden" href="/add">Add books</a>
		{/if}
		<a class="button min-[30.0625rem]:hidden" href="/requests">Requests</a>
		{#if data.libraries.length > 1}
			<select
				class="field w-auto"
				aria-label="Library"
				value={query.library ?? ''}
				onchange={(e) => change({ library: e.currentTarget.value })}
			>
				<option value="">All libraries</option>
				{#each data.libraries as library (library.id)}
					<option value={library.id}>{library.name}</option>
				{/each}
			</select>
		{/if}
		<select
			class="field w-auto"
			aria-label="Format"
			value={query.kind ?? ''}
			onchange={(e) => change({ kind: e.currentTarget.value })}
		>
			<option value="">All formats</option>
			<option value="audiobook">Audiobooks</option>
			<option value="ebook">Ebooks</option>
		</select>
		<select
			class="field w-auto"
			aria-label="Sort by"
			value={sort}
			onchange={(e) => {
				const [by = '', order = ''] = e.currentTarget.value.split(':');
				void change({ sort: by, order: order === 'desc' ? order : '' });
			}}
		>
			{#if query.q}<option value="relevance:asc">Best match</option>{/if}
			{#if query.series}<option value="sequence:asc">Series order</option>{/if}
			<option value="title:asc">Title</option>
			<option value="author:asc">Author</option>
			<option value="added:desc">Newest first</option>
			<option value="year:desc">Year, latest first</option>
			<option value="year:asc">Year, earliest first</option>
		</select>
	</div>
</div>

{#if session.user?.can_edit}
	<div class="mb-4 flex flex-wrap items-center gap-3">
		{#if picking}
			<span role="status">{count(picked.size, 'book')} picked</span>
			{#if picked.size > 0}
				<a class="button button-main" href="/match">Look up picked books</a>
			{/if}
			<button class="button" onclick={() => data.works.items.forEach((w) => picked.add(w.id))}>
				Pick all on this page
			</button>
			<button class="button" onclick={stopPicking}>Done picking</button>
		{:else}
			{#if data.works.items.length > 0}
				<button class="button" onclick={() => (picking = true)}>Pick books</button>
			{/if}
			<a class="button" href={query.library ? `/match?library=${query.library}` : '/match'}>
				Look up many books
			</a>
		{/if}
	</div>
{/if}

{#if data.works.items.length > 0}
	<Shelf
		works={data.works.items}
		seriesId={query.series}
		label={data.heading}
		picked={picking ? picked : undefined}
	/>
{:else}
	<p class="max-w-lg py-10 text-soft">
		{#if query.q}
			Nothing matches. Try fewer words, or only the start of a name. If the book isn't here,
			<a class="link underline" href="/requests?title={encodeURIComponent(query.q)}">ask for it</a>.
		{:else}
			No books here. Choose another format or library.
		{/if}
	</p>
{/if}

{#if pages > 1}
	<nav aria-label="Pages" class="mt-10 flex items-center justify-center gap-4">
		{#if data.works.page > 1}
			<a class="button" rel="prev" href={address({ page: String(data.works.page - 1) })}>
				Previous
			</a>
		{/if}
		<span>Page {data.works.page} of {pages.toLocaleString()}</span>
		{#if data.works.page < pages}
			<a class="button" rel="next" href={address({ page: String(data.works.page + 1) })}>Next</a>
		{/if}
	</nav>
{/if}
