<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { api, messageOf, ok, type MatchRun, type MatchStatus } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { count } from '#lib/format.ts';
	import { picked } from '#lib/matching.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import Results from './Results.svelte';

	let { data } = $props();
	let status = $state<MatchStatus>(untrack(() => data.status));
	const run = $derived(status.run);
	const counts = $derived(run?.counts);
	/** A plugin needs nothing turned on; a built-in source does. */
	const usable = $derived(!!run && (run.plugin || status.enabled));
	const available = $derived(status.sources.some((s) => s.enabled) || data.plugins.length > 0);
	const working = $derived(
		!!run && usable && (run.state === 'looking' || run.counts.covers_waiting > 0)
	);
	const nameOf = (current: MatchRun) => current.source_name ?? 'a plugin that was removed';
	/** A new run would throw this one away, so it has to be finished or discarded first. */
	const unfinished = $derived(
		!!run && (run.state === 'looking' || run.counts.proposed + run.counts.covers_waiting > 0)
	);

	let library = $state(
		untrack(() => page.url.searchParams.get('library') || data.libraries[0]?.id || '')
	);
	let applyConfident = $state(false);
	const open = $derived(status.sources.filter((s) => s.enabled));
	/** What may be asked: the built-in sources that are on, and plugins. */
	const choices = $derived([
		...open.map((s) => ({ id: s.id as string, name: s.name, plugin: false })),
		...data.plugins.map((p) => ({ id: p.id, name: p.name, plugin: true }))
	]);
	let picks = $state('');
	const source = $derived(choices.find((s) => s.id === picks) ?? choices[0]);
	let lost = $state('');
	const starting = new Task();
	const stopping = new Task();
	let discarding = $state<Confirm>();

	async function refresh() {
		status = await ok(api.GET('/api/v1/matching'));
	}

	$effect(() => {
		if (!working) return;
		let timer: ReturnType<typeof setTimeout>;
		let over = false;
		const poll = async () => {
			try {
				await refresh();
				lost = '';
			} catch (error) {
				lost = messageOf(error);
			}
			if (!over) timer = setTimeout(poll, 2000);
		};
		timer = setTimeout(poll, 1000);
		return () => {
			over = true;
			clearTimeout(timer);
		};
	});

	function start(books: { work_ids: string[] } | { missing_in: string }) {
		void starting.run(async () => {
			const body = {
				...books,
				source: source?.id,
				// A plugin's matches are never used without a person looking.
				apply_confident: !source?.plugin && applyConfident
			};
			status = await ok(api.POST('/api/v1/matching', { body }));
			if ('work_ids' in books) picked.clear();
		});
	}
	const cancel = () =>
		stopping.run(async () => {
			status = await ok(api.POST('/api/v1/matching/cancel'));
		}, 'Stopped. What was found so far is below.');
	const discard = () =>
		stopping.run(async () => {
			status = await ok(api.DELETE('/api/v1/matching'));
		});

	const looked = $derived(counts ? counts.total - counts.waiting : 0);
</script>

<svelte:head><title>Look up many books – {instance.name}</title></svelte:head>

<div class="max-w-3xl">
	<h1 class="title-page">Look up many books</h1>
	<p class="mt-2 text-soft">
		Finds details and covers for several books, one at a time, on a source an administrator turned
		on or through a plugin. Your files stay as they are, and nothing you edited by hand is changed.
	</p>

	{#if run ? !usable : !available}
		<p class="panel mt-6 px-4 py-3">
			{run && available
				? `${nameOf(run)} is turned off, so this lookup waits.`
				: 'Looking up details online is off.'}
			{#if session.user?.role === 'admin'}
				You can turn it on in <a class="link underline" href="/settings/libraries">Libraries</a>.
			{:else}
				An administrator can turn it on.
			{/if}
		</p>
	{/if}

	{#if run && counts}
		<section class="mt-6 panel p-4" aria-labelledby="progress-heading">
			<h2 id="progress-heading" class="title-section">
				{run.state === 'looking' ? 'Looking up' : run.state === 'done' ? 'Finished' : 'Stopped'}
			</h2>
			<p class="mt-1" role="status">
				{looked.toLocaleString()} of {count(counts.total, 'book')} looked up.
				{#if counts.proposed}{counts.proposed.toLocaleString()} to review.{/if}
				{#if counts.applied}{counts.applied.toLocaleString()} updated.{/if}
				{#if counts.covers_waiting}
					{count(counts.covers_waiting, 'cover')} still to fetch.
				{/if}
			</p>
			<div
				class="progress-line mt-3"
				role="progressbar"
				aria-label="Books looked up"
				aria-valuemin="0"
				aria-valuemax={counts.total}
				aria-valuenow={looked}
			>
				<span style:width="{counts.total ? (looked / counts.total) * 100 : 0}%"></span>
			</div>
			{#if run.note}<div class="mt-3"><Notice>{run.note} It will be tried again.</Notice></div>{/if}
			{#if run.state === 'looking'}
				<p class="mt-3 text-sm text-soft">
					This carries on if you leave the page or the server restarts.
					{#if run.plugin}
						{nameOf(run)} is asked one book at a time.
					{:else}
						{nameOf(run)} is asked slowly, so a few hundred books take a while.
					{/if}
				</p>
			{/if}
			<div class="mt-4 flex flex-wrap gap-3">
				{#if run.state === 'looking'}
					<button class="button" onclick={cancel} disabled={stopping.busy}>Stop looking</button>
				{/if}
				<button
					class="button button-danger"
					onclick={() => discarding?.open()}
					disabled={stopping.busy}
				>
					Discard this lookup
				</button>
			</div>
		</section>
	{/if}
	{#if lost}<div class="mt-4"><Notice>{lost}</Notice></div>{/if}
	{#if stopping.error}<div class="mt-4"><Notice>{stopping.error}</Notice></div>{/if}
	{#if stopping.done}<div class="mt-4"><Notice tone="done">{stopping.done}</Notice></div>{/if}

	{#if picked.size > 0 && unfinished}
		<p class="mt-4" role="status">
			You picked {count(picked.size, 'book')}. Finish reviewing this lookup, or discard it, to look
			them up.
		</p>
	{/if}

	{#if source && !unfinished}
		<section class="mt-8">
			<h2 class="title-section">{run ? 'Look up more' : 'Choose books'}</h2>
			{#if choices.length > 1}
				<label class="mt-4 flex flex-col gap-1.5 font-medium">
					Look in
					<select class="field w-fit max-w-full" bind:value={() => source.id, (v) => (picks = v)}>
						{#each choices as option (option.id)}
							<option value={option.id}>{option.name}</option>
						{/each}
					</select>
				</label>
			{/if}
			<p class="mt-2 text-soft">
				Each book's title and first author are sent to {source.name}. One lookup takes at most 500
				books.
			</p>
			{#if source.plugin}
				<p class="mt-4 text-sm text-soft">
					Nothing a plugin finds is used until you have looked at it.
				</p>
			{:else}
				<label class="mt-4 flex min-h-11 items-start gap-3">
					<input
						type="checkbox"
						class="mt-1 size-4"
						bind:checked={applyConfident}
						aria-describedby="certain"
					/>
					<span class="font-medium">Use certain matches without asking</span>
				</label>
				<p id="certain" class="ml-7 text-sm text-soft">
					A match is certain only when the title is the same, apart from capitals, accents and
					punctuation; it names exactly the same authors, spelled the same way; no other result fits
					as well; and it wasn't first published after the year your book gives. Even then, only
					empty details are filled. Everything else waits for you to look at it.
				</p>
			{/if}
			{#if picked.size > 0}
				<div class="mt-4 flex flex-wrap gap-3">
					<button
						class="button button-main"
						onclick={() => start({ work_ids: [...picked] })}
						disabled={starting.busy}
					>
						Look up {count(picked.size, 'picked book')}
					</button>
					<button class="button" onclick={() => picked.clear()}>Clear the picked books</button>
				</div>
			{/if}
			{#if data.libraries.length > 0}
				<div class="mt-4 flex flex-wrap items-center gap-3">
					{#if data.libraries.length > 1}
						<select class="field w-auto" aria-label="Library to look up" bind:value={library}>
							{#each data.libraries as entry (entry.id)}
								<option value={entry.id}>{entry.name}</option>
							{/each}
						</select>
					{/if}
					<button
						class={['button', picked.size === 0 && 'button-main']}
						onclick={() => start({ missing_in: library })}
						disabled={starting.busy}
					>
						Look up books missing details
					</button>
				</div>
				<p class="mt-2 text-sm text-soft">
					Books without a description, cover, year, genre or author. Or
					<a class="link underline" href="/library">pick books in the library</a>.
				</p>
			{:else}
				<p class="mt-4 text-soft">There are no libraries you can see yet.</p>
			{/if}
			{#if starting.error}<div class="mt-4"><Notice>{starting.error}</Notice></div>{/if}
		</section>
	{/if}

	{#if run}
		<Results {run} source={nameOf(run)} enabled={usable} onchange={refresh} />
	{/if}
</div>

<Confirm
	bind:this={discarding}
	title="Discard this lookup?"
	body="What was found and not yet accepted is forgotten. Books keep what was already applied."
	action="Discard"
	onconfirm={discard}
/>
