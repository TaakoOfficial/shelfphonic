<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import {
		Check,
		CircleCheck,
		Download,
		ListMinus,
		ListPlus,
		Pause,
		Play,
		RotateCcw,
		Trash2,
		X
	} from '@lucide/svelte';
	import { api, ok, type Episode, type NoteBlock } from '#lib/api/client.ts';
	import KeepButton from '#lib/components/KeepButton.svelte';
	import Notes from '#lib/components/Notes.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { bytes, duration, fraction } from '#lib/format.ts';
	import { outbox } from '#lib/outbox.ts';
	import { player } from '#lib/player.svelte.ts';
	import { queue } from '#lib/queue.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { episode, podcast }: { episode: Episode; podcast: string } = $props();

	const manage = $derived(session.user?.can_manage_podcasts ?? false);
	const current = $derived(player.episode?.episode.id === episode.id);
	const playing = $derived(current && player.playing);
	const progress = $derived(episode.progress);
	const begun = $derived(!!progress && !progress.finished && progress.position_ms > 0);
	const date = $derived(
		episode.published_at
			? new Date(episode.published_at).toLocaleDateString(undefined, { dateStyle: 'medium' })
			: null
	);
	const task = new Task();
	let notes = $state.raw<NoteBlock[] | null>(null);
	let open = $state(false);

	const path = $derived({ id: episode.id });

	async function act(work: () => Promise<unknown>) {
		if (await task.run(work)) await invalidateAll();
	}

	function play() {
		if (playing) player.pause();
		else if (current) player.play();
		else void player.openEpisode(episode.id);
	}

	const queued = $derived(queue.has(episode.id));
	let full = $state(false);
	function enqueue() {
		if (queued) return queue.remove(episode.id);
		full = !queue.add({
			kind: 'episode',
			id: episode.id,
			page: episode.podcast_id,
			title: episode.title,
			by: podcast
		});
	}

	/** Marking goes through the server's rules, so the player must not overwrite it. */
	async function mark(played: boolean) {
		if (current) player.close();
		await outbox.flush();
		await act(() =>
			played
				? ok(
						api.PUT('/api/v1/episodes/{id}/progress', {
							params: { path },
							body: { position_ms: episode.duration_ms ?? 0, finished: true }
						})
					)
				: ok(api.DELETE('/api/v1/episodes/{id}/progress', { params: { path } }))
		);
	}

	async function showNotes() {
		open = !open;
		if (!open || notes) return;
		await task.run(async () => {
			notes = (await ok(api.GET('/api/v1/episodes/{id}', { params: { path } }))).notes;
		});
	}
</script>

<li class="border-b border-line py-4">
	<div class="flex items-start gap-3">
		<button
			class="button size-11 shrink-0 rounded-full p-0"
			onclick={play}
			aria-label="{playing ? 'Pause' : begun ? 'Resume' : 'Play'} {episode.title}"
		>
			{#if playing}
				<Pause size={18} fill="currentColor" aria-hidden="true" />
			{:else}
				<Play size={18} fill="currentColor" aria-hidden="true" />
			{/if}
		</button>
		<div class="min-w-0 flex-1">
			<h3 class="font-medium break-words">{episode.title}</h3>
			<p class="flex flex-wrap items-center gap-x-3 text-sm text-soft">
				{#if date}<span>{date}</span>{/if}
				{#if episode.audio_type.startsWith('video/')}<span>Video</span>{/if}
				{#if begun && episode.duration_ms && progress}
					<span>{duration(Math.max(episode.duration_ms - progress.position_ms, 0))} left</span>
				{:else if episode.duration_ms}
					<span>{duration(episode.duration_ms)}</span>
				{/if}
				{#if progress?.finished}
					<span class="inline-flex items-center gap-1">
						<CircleCheck size={14} aria-hidden="true" />Played
					</span>
				{/if}
				{#if episode.download === 'done'}
					<span>On the server{episode.size ? `, ${bytes(episode.size)}` : ''}</span>
				{:else if episode.download === 'queued'}
					<span role="status">Waiting to download</span>
				{:else if episode.download === 'downloading'}
					<span role="status">Downloading…</span>
				{/if}
			</p>
			{#if begun && progress}
				<div class="progress-line mt-2 max-w-xs">
					<span style:width="{fraction({ ...progress, duration_ms: episode.duration_ms }) * 100}%"
					></span>
				</div>
			{/if}
			{#if episode.download === 'failed' && manage}
				<p class="mt-1 text-sm text-danger">
					Download failed. {episode.download_error}
				</p>
			{/if}
			<div class="mt-2 flex flex-wrap gap-2">
				<button class="button small" aria-expanded={open} onclick={showNotes}>Show notes</button>
				<button class="button small" onclick={enqueue}>
					{#if queued}
						<ListMinus size={14} aria-hidden="true" />Remove from queue
					{:else}
						<ListPlus size={14} aria-hidden="true" />Add to queue
					{/if}
				</button>
				<button class="button small" disabled={task.busy} onclick={() => mark(!progress?.finished)}>
					{#if progress?.finished}
						<RotateCcw size={14} aria-hidden="true" />Mark as not played
					{:else}
						<Check size={14} aria-hidden="true" />Mark as played
					{/if}
				</button>
				{#if manage}
					{#if episode.download === 'none' || episode.download === 'failed'}
						<button
							class="button small"
							disabled={task.busy}
							onclick={() =>
								act(() => ok(api.POST('/api/v1/episodes/{id}/download', { params: { path } })))}
						>
							<Download size={14} aria-hidden="true" />
							{episode.download === 'failed' ? 'Try again' : 'Download to server'}
						</button>
					{:else}
						<button
							class="button small"
							disabled={task.busy}
							onclick={() =>
								act(() => ok(api.DELETE('/api/v1/episodes/{id}/download', { params: { path } })))}
						>
							{#if episode.download === 'done'}
								<Trash2 size={14} aria-hidden="true" />Remove download
							{:else}
								<X size={14} aria-hidden="true" />Stop downloading
							{/if}
						</button>
					{/if}
				{/if}
			</div>
			{#if task.error}<div class="mt-2"><Notice>{task.error}</Notice></div>{/if}
			{#if full}<div class="mt-2"><Notice>The play queue is full.</Notice></div>{/if}
			<div class="mt-2">
				<KeepButton
					small
					wanted={{
						kind: 'episode',
						id: episode.id,
						page: episode.podcast_id,
						title: episode.title,
						by: podcast
					}}
				/>
			</div>
			{#if open && notes}
				<div class="mt-3">
					{#if notes.length > 0}
						<Notes blocks={notes} />
					{:else}
						<p class="text-soft">This episode has no show notes.</p>
					{/if}
				</div>
			{/if}
		</div>
	</div>
</li>

<style>
	.small {
		min-height: 2.25rem;
		padding: 0.25rem 0.75rem;
		font-size: 0.875rem;
	}
</style>
