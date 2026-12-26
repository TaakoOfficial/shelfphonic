<script lang="ts">
	/** Everything marked in the book: going to it, its note, and taking it away. */
	import { tick } from 'svelte';
	import { X } from '@lucide/svelte';
	import type { Annotation, Colour } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { COLOURS, type Annotations } from '#lib/reader/annotations.svelte.ts';

	interface Props {
		edition: string;
		store: Annotations;
		/** A comic, where pages are bookmarked and nothing is highlighted. */
		paged: boolean;
		/** Ids whose words are not in the book any more. */
		missing: ReadonlySet<string>;
		/** Whether this page has a bookmark already. */
		marked: (a: Annotation) => boolean;
		onbookmark: () => Promise<unknown>;
		/** Goes there, and says why not if it can't. */
		onjump: (a: Annotation) => Promise<string | null>;
		/** The sentences on this page, to choose one without a pointer. */
		sentences: () => { start: number; end: number; text: string }[];
		onsentence: (span: { start: number; end: number }) => void;
	}
	let { edition, store, paged, missing, marked, onbookmark, onjump, sentences, onsentence }: Props =
		$props();

	let dialog = $state<HTMLDialogElement>();
	let confirm = $state<Confirm>();
	let here = $state.raw(false);
	let offered = $state.raw<ReturnType<Props['sentences']> | null>(null);
	let editing = $state<string | null>(null);
	let draft = $state('');
	let doomed: Annotation | null = null;
	let looking = $state<string | null>(null);
	let problem = $state.raw<{ id: string; message: string } | null>(null);

	const title = $derived(paged ? 'Bookmarks' : 'Notes and highlights');
	const address = (format: string) =>
		`/api/v1/editions/${edition}/annotations/export?format=${format}`;

	const look = () => (here = store.list.some((a) => a.kind === 'bookmark' && marked(a)));

	/** Opens the list, at one annotation if it is named. */
	export async function open(id?: string, edit = false) {
		offered = null;
		problem = null;
		editing = null;
		look();
		if (!dialog?.open) dialog?.showModal();
		const found = store.list.find((a) => a.id === id);
		if (!found) return;
		if (edit) start(found);
		await tick();
		const item = dialog?.querySelector<HTMLElement>(`[data-id="${found.id}"]`);
		item?.scrollIntoView({ block: 'nearest' });
		(item?.querySelector<HTMLElement>('textarea') ?? item?.querySelector('button'))?.focus();
	}
	export const close = () => dialog?.close();

	function start(a: Annotation) {
		editing = a.id;
		draft = a.note;
	}

	async function save(event: SubmitEvent, id: string) {
		event.preventDefault();
		if (await store.change(id, { note: draft })) editing = null;
	}

	async function go(a: Annotation) {
		problem = null;
		looking = a.id;
		const why = await onjump(a);
		looking = null;
		if (why) problem = { id: a.id, message: why };
		else close();
	}

	function remove(a: Annotation) {
		if (!a.note) return void store.remove(a.id).then(look);
		doomed = a;
		confirm?.open();
	}

	async function bookmark() {
		await onbookmark();
		look();
	}

	const heading = (a: Annotation) =>
		`${a.kind === 'highlight' ? 'Highlight' : 'Bookmark'} · ${
			a.page ? `Page ${a.page}` : (a.anchor?.heading ?? '')
		}`;
</script>

<dialog bind:this={dialog} aria-labelledby="annotations-title" class="panel sheet">
	<div class="mb-2 flex items-center justify-between gap-4">
		<h2 id="annotations-title" class="title-section">{title}</h2>
		<button class="tool" onclick={close} aria-label="Close {title.toLowerCase()}">
			<X size={20} />
		</button>
	</div>

	{#if store.offline}
		<p class="mb-3 text-sm text-soft" role="status">
			You're offline. Changes are saved on this device and sent when the connection returns.
		</p>
	{/if}
	{#if store.error}
		<div class="mb-3"><Notice>{store.error}</Notice></div>
	{/if}
	{#each store.problems as trouble (trouble.id)}
		<div class="mb-3">
			<Notice>
				{trouble.message}
				{#if trouble.text}<span class="block break-words">“{trouble.text}”</span>{/if}
			</Notice>
			<button class="button mt-1" onclick={() => store.dismiss(trouble.id)}>Dismiss</button>
		</div>
	{/each}

	<div class="mb-3 flex flex-wrap items-center gap-2">
		{#if here}
			<p class="text-sm text-soft" role="status">This page is bookmarked.</p>
		{:else}
			<button class="button" onclick={bookmark}>Bookmark this page</button>
		{/if}
		{#if !paged}
			<button
				class="button"
				aria-expanded={offered !== null}
				onclick={() => (offered = offered ? null : sentences())}
			>
				Highlight a sentence
			</button>
		{/if}
	</div>
	{#if offered}
		<ul class="mb-3 border-b border-line pb-3" aria-label="Sentences on this page">
			{#each offered as sentence (sentence.start)}
				<li>
					<button
						class="line-clamp-2 w-full rounded-lg px-2 py-2.5 text-left hover:bg-raised"
						onclick={() => {
							close();
							onsentence(sentence);
						}}
					>
						{sentence.text}
					</button>
				</li>
			{:else}
				<li class="text-sm text-soft">No sentence begins on this page.</li>
			{/each}
		</ul>
	{/if}

	{#if !store.loaded && store.list.length === 0}
		{#if !store.error && !store.offline}
			<p class="text-soft" role="status">Loading…</p>
		{/if}
	{:else if store.list.length === 0}
		<p class="text-soft">
			{paged
				? 'Nothing is bookmarked yet.'
				: 'Nothing yet. Select words in the book to highlight them, or bookmark a page.'}
		</p>
	{:else}
		<ul aria-label={title}>
			{#each store.list as a (a.id)}
				<li data-id={a.id} class="border-t border-line py-3">
					<p id="about-{a.id}" class="text-sm text-soft">
						{heading(a)}{store.waiting.has(a.id) ? ' · Waiting to be sent' : ''}
					</p>
					{#if a.anchor?.quote}
						<blockquote class="quote line-clamp-4" data-colour={a.colour}>
							{a.anchor.quote}
						</blockquote>
					{/if}
					{#if editing === a.id}
						<form onsubmit={(event) => save(event, a.id)}>
							<label class="block text-sm" for="note-{a.id}">Note</label>
							<textarea
								id="note-{a.id}"
								class="field w-full"
								rows="4"
								maxlength="10000"
								bind:value={draft}></textarea>
							<div class="mt-1 flex justify-end gap-2">
								<button type="button" class="button" onclick={() => (editing = null)}>
									Cancel
								</button>
								<button class="button button-main">Save note</button>
							</div>
						</form>
					{:else if a.note}
						<p class="mt-1 break-words whitespace-pre-wrap">{a.note}</p>
					{/if}
					{#if problem?.id === a.id}
						<div class="mt-2"><Notice>{problem.message}</Notice></div>
					{:else if missing.has(a.id)}
						<p class="mt-2 text-sm text-danger">
							This passage can't be found in the book as it is now.
						</p>
					{/if}
					<div class="mt-2 flex flex-wrap items-center gap-2">
						<button
							class="button"
							aria-describedby="about-{a.id}"
							disabled={looking !== null}
							onclick={() => go(a)}
						>
							{looking === a.id ? 'Looking…' : 'Go to'}
						</button>
						{#if editing !== a.id}
							<button class="button" aria-describedby="about-{a.id}" onclick={() => start(a)}>
								{a.note ? 'Edit note' : 'Add note'}
							</button>
						{/if}
						{#if a.colour}
							<select
								class="field"
								aria-label="Highlight colour"
								aria-describedby="about-{a.id}"
								value={a.colour}
								onchange={(event) =>
									store.change(a.id, { colour: event.currentTarget.value as Colour })}
							>
								{#each COLOURS as [colour, label] (colour)}
									<option value={colour}>{label}</option>
								{/each}
							</select>
						{/if}
						<button class="button" aria-describedby="about-{a.id}" onclick={() => remove(a)}>
							Remove
						</button>
					</div>
				</li>
			{/each}
		</ul>
		{#if !store.offline}
			<p class="mt-3 flex flex-wrap items-center gap-2 border-t border-line pt-3 text-sm">
				Export as
				<a class="button" href={address('markdown')} download>Markdown</a>
				<a class="button" href={address('json')} download>JSON</a>
			</p>
		{/if}
	{/if}
</dialog>

<Confirm
	bind:this={confirm}
	title="Remove this?"
	body="Its note is deleted too."
	action="Remove"
	onconfirm={() => doomed && void store.remove(doomed.id).then(look)}
/>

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
