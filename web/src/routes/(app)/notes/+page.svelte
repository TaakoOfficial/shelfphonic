<script lang="ts">
	/** Highlights and notes from every book, to search and to go back to. */
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import Notice from '#lib/components/Notice.svelte';
	import { count } from '#lib/format.ts';
	import { instance } from '#lib/instance.svelte.ts';
	import { sync } from '#lib/offline/sync.svelte.ts';
	import { COLOURS } from '#lib/reader/annotations.svelte.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import { PER_PAGE } from './+page.ts';

	type Found = components['schemas']['FoundAnnotation'];

	let { data } = $props();

	const pages = $derived(Math.max(1, Math.ceil((data.found?.total ?? 0) / PER_PAGE)));
	const filtered = $derived(Boolean(data.q || data.show || data.colour));

	// Follows the address, and takes what is typed until the address next changes.
	let q = $derived(data.q);

	function address(changes: Record<string, string>) {
		const next = new SvelteURLSearchParams(page.url.search);
		for (const [name, value] of Object.entries(changes)) {
			if (value) next.set(name, value);
			else next.delete(name);
		}
		const query = next.toString();
		return query ? `/notes?${query}` : '/notes';
	}

	const filter = (changes: Record<string, string>) =>
		goto(address({ q: q.trim(), ...changes, page: '' }), { reset: false });

	function search(event: SubmitEvent) {
		event.preventDefault();
		void filter({});
	}

	const about = ({ annotation: a }: Found) =>
		[
			a.kind === 'highlight' ? 'Highlight' : 'Bookmark',
			a.page ? `Page ${a.page}` : a.anchor?.heading
		]
			.filter(Boolean)
			.join(' · ');
	const link = ({ work_id, annotation }: Found) =>
		`/book/${work_id}/read/${annotation.edition_id}?mark=${annotation.id}`;
</script>

<svelte:head><title>Notes and highlights – {instance.name}</title></svelte:head>

<h1 class="title-page mb-6">Notes and highlights</h1>

{#each sync.problems as problem (problem.id)}
	<div class="mb-3">
		<Notice>
			{problem.message}
			{#if problem.text}<span class="block break-words">“{problem.text}”</span>{/if}
		</Notice>
		<button class="button mt-1" onclick={() => sync.dismiss(problem.id)}>Dismiss</button>
	</div>
{/each}

<form
	role="search"
	aria-label="Search your notes"
	class="mb-6 flex flex-wrap items-end gap-2"
	onsubmit={search}
>
	<label class="min-w-48 flex-1 text-sm text-soft">
		Words in a passage, note or title
		<input type="search" class="field w-full" bind:value={q} />
	</label>
	<label class="text-sm text-soft">
		Show
		<select
			class="field block"
			value={data.show ?? ''}
			onchange={(event) => filter({ show: event.currentTarget.value })}
		>
			<option value="">Everything</option>
			<option value="highlights">Highlights</option>
			<option value="notes">With a note</option>
			<option value="bookmarks">Bookmarks</option>
		</select>
	</label>
	<label class="text-sm text-soft">
		Colour
		<select
			class="field block"
			value={data.colour ?? ''}
			onchange={(event) => filter({ colour: event.currentTarget.value })}
		>
			<option value="">Any</option>
			{#each COLOURS as [colour, label] (colour)}
				<option value={colour}>{label}</option>
			{/each}
		</select>
	</label>
	<button class="button button-main">Search</button>
</form>

{#if !data.found}
	<p class="text-soft" role="status">
		You're offline. This list needs a connection. The marks in a book kept on this device are still
		in its reader.
	</p>
{:else if data.found.total === 0}
	<p class="max-w-lg text-soft">
		{filtered
			? 'Nothing matches.'
			: 'Nothing yet. Highlight words or bookmark a page while reading, and it appears here.'}
	</p>
{:else}
	<p class="mb-2 text-sm text-soft" role="status">{count(data.found.total, 'result')}</p>
	<ul aria-label="Notes and highlights" class="max-w-3xl">
		{#each data.found.items as found (found.annotation.id)}
			{let a = $derived(found.annotation)}
			<li class="border-t border-line py-4">
				<h2 class="font-serif font-semibold break-words">{found.title}</h2>
				<p id="about-{a.id}" class="text-sm text-soft">{about(found)}</p>
				{#if a.anchor?.quote}
					<blockquote class="quote line-clamp-4" data-colour={a.colour}>
						{a.anchor.quote}
					</blockquote>
				{/if}
				{#if a.note}<p class="mt-1 break-words whitespace-pre-wrap">{a.note}</p>{/if}
				<a class="button mt-2 inline-flex" href={link(found)} aria-describedby="about-{a.id}">
					Go to
				</a>
			</li>
		{/each}
	</ul>
	{#if pages > 1}
		<nav aria-label="Pages" class="mt-4 flex items-center gap-3">
			{#if data.page > 1}
				<a class="button" href={address({ page: String(data.page - 1) })}>Previous</a>
			{/if}
			<span class="text-sm text-soft">Page {data.page} of {pages}</span>
			{#if data.page < pages}
				<a class="button" href={address({ page: String(data.page + 1) })}>Next</a>
			{/if}
		</nav>
	{/if}
{/if}

<style>
	.quote {
		margin-top: 0.25rem;
		border-left: 4px solid var(--line);
		padding-left: 0.5rem;
		font-family: var(--font-serif);
		overflow-wrap: break-word;
	}
	.quote[data-colour='yellow'] {
		border-color: #d9a900;
	}
	.quote[data-colour='green'] {
		border-color: #4aa33a;
	}
	.quote[data-colour='blue'] {
		border-color: #3b86cc;
	}
	.quote[data-colour='pink'] {
		border-color: #d4558a;
	}
</style>
