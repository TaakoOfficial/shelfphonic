<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { untrack } from 'svelte';
	import { goto, invalidateAll } from '$app/navigation';
	import { RefreshCw } from '@lucide/svelte';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Cover from '#lib/components/Cover.svelte';
	import Notes from '#lib/components/Notes.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { count, when } from '#lib/format.ts';
	import { player } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import EpisodeRow from './EpisodeRow.svelte';

	let { data } = $props();
	const podcast = $derived(data.podcast);
	const path = $derived({ id: podcast.id });
	const manage = $derived(session.user?.can_manage_podcasts ?? false);
	const task = new Task();
	let confirm = $state<Confirm>();

	async function refresh() {
		await task.run(
			() => ok(api.POST('/api/v1/podcasts/{id}/refresh', { params: { path } })),
			'The feed is up to date.'
		);
		await invalidateAll();
	}

	async function change(body: { auto_download?: boolean; keep?: number }) {
		await task.run(
			() => ok(api.PATCH('/api/v1/podcasts/{id}', { params: { path }, body })),
			'Saved.'
		);
		await invalidateAll();
	}

	async function remove() {
		if (player.episode?.episode.podcast_id === podcast.id) player.close();
		if (await task.run(() => ok(api.DELETE('/api/v1/podcasts/{id}', { params: { path } })))) {
			await goto('/podcasts', { invalidateAll: true });
		}
	}

	const busy = $derived(
		data.episodes.some((e) => e.download === 'queued' || e.download === 'downloading')
	);
	$effect(() => {
		if (!busy) return;
		const timer = setInterval(() => void invalidateAll(), 2000);
		return () => clearInterval(timer);
	});

	// What was said about one podcast is not true of the next.
	$effect(() => {
		void podcast.id;
		untrack(() => (task.done = task.error = ''));
	});

	/** When the player saves a position, the row for it is out of date. */
	let was = player.playing;
	$effect(() => {
		const playing = player.playing;
		if (was && !playing) setTimeout(() => void invalidateAll(), 500);
		was = playing;
	});
</script>

<svelte:head><title>{podcast.title} – {instance.name}</title></svelte:head>

<div class="flex flex-col gap-5 sm:flex-row">
	<div class="size-40 shrink-0 overflow-hidden rounded-lg">
		{#key podcast.id}
			<Cover
				id={podcast.id}
				title={podcast.title}
				author={podcast.author}
				cover={podcast.cover}
				src="/api/v1/podcasts/{podcast.id}/cover?size=large&v={podcast.cover?.version}"
			/>
		{/key}
	</div>
	<div class="min-w-0">
		<h1 class="title-page break-words">{podcast.title}</h1>
		{#if podcast.author}<p class="text-soft">{podcast.author}</p>{/if}
		{#if data.description.length > 0}
			<div class="mt-3"><Notes blocks={data.description} /></div>
		{/if}
		{#if data.site_url}
			<p class="mt-2">
				<a class="link" href={data.site_url} target="_blank" rel="noopener noreferrer nofollow">
					Website
				</a>
			</p>
		{/if}
	</div>
</div>

{#if podcast.last_error}
	<div class="mt-5"><Notice>The last refresh failed. {podcast.last_error}</Notice></div>
{/if}

{#if manage}
	<section class="panel mt-5 flex flex-col gap-3 p-4" aria-labelledby="settings-heading">
		<h2 id="settings-heading" class="title-section">Downloads and feed</h2>
		<label class="flex min-h-9 items-center gap-3">
			<input
				type="checkbox"
				class="size-5 accent-accent"
				checked={data.auto_download}
				onchange={(e) => change({ auto_download: e.currentTarget.checked })}
			/>
			Download new episodes to the server
		</label>
		<label class="flex max-w-xs flex-col gap-1.5">
			Automatic downloads to keep
			<select
				class="field"
				value={data.keep}
				onchange={(e) => change({ keep: Number(e.currentTarget.value) })}
			>
				{#each [...new Set([0, 1, 3, 10, 25, data.keep])].sort((a, b) => a - b) as n (n)}
					<option value={n}>{n === 0 ? 'Every episode' : `The newest ${n}`}</option>
				{/each}
			</select>
		</label>
		{#if data.feed_url}
			<p class="text-sm break-all text-soft">Feed: {data.feed_url}</p>
		{/if}
		{#if podcast.refreshed_at}
			<p class="text-sm text-soft">Last read {when(podcast.refreshed_at)}</p>
		{/if}
		<div class="flex flex-wrap gap-3">
			<button class="button" disabled={task.busy} onclick={refresh}>
				<RefreshCw size={16} aria-hidden="true" />Refresh now
			</button>
			<button class="button button-danger" onclick={() => confirm?.open()}>Remove podcast</button>
		</div>
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		{#if task.done}<Notice tone="done">{task.done}</Notice>{/if}
	</section>
	<Confirm
		bind:this={confirm}
		title="Remove {podcast.title}?"
		body="Its downloads, and everyone’s places in its episodes, are removed for good."
		action="Remove podcast"
		onconfirm={remove}
	/>
{/if}

<section class="mt-8" aria-labelledby="episodes-heading">
	<div class="flex flex-wrap justify-between gap-x-4 border-b border-line pb-2">
		<h2 id="episodes-heading" class="title-section">Episodes</h2>
		<span class="text-soft">{count(podcast.episode_count, 'episode')}</span>
	</div>
	{#if data.episodes.length === 0}
		<p class="mt-3 text-soft">
			{podcast.refreshed_at
				? 'This feed has no episodes that can be played here.'
				: 'The feed has not been read yet. Episodes appear here once it has.'}
		</p>
	{:else}
		<ul aria-labelledby="episodes-heading">
			{#each data.episodes as episode (episode.id)}
				<EpisodeRow {episode} podcast={podcast.title} />
			{/each}
		</ul>
	{/if}
	{#if data.page > 0 || data.more}
		<nav aria-label="Pages" class="mt-6 flex justify-between gap-3">
			{#if data.page > 0}<a class="button" href="?page={data.page - 1}">Newer</a>{/if}
			{#if data.more}<a class="button ml-auto" href="?page={data.page + 1}">Older</a>{/if}
		</nav>
	{/if}
</section>
