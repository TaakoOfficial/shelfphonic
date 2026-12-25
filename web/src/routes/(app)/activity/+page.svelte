<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type Job } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { count, when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const active = $derived(data.jobs.some((j) => j.state === 'running' || j.state === 'queued'));
	const task = new Task();

	$effect(() => {
		if (!active) return;
		const timer = setInterval(() => {
			if (document.visibilityState === 'visible') void invalidateAll();
		}, 1000);
		return () => clearInterval(timer);
	});

	const STATES: Record<Job['state'], string> = {
		queued: 'Waiting',
		running: 'Scanning',
		paused: 'Paused',
		completed: 'Finished',
		failed: 'Stopped by a problem',
		cancelled: 'Cancelled'
	};

	const act = (job: Job, action: 'pause' | 'resume' | 'cancel') =>
		task.run(async () => {
			await ok(api.POST(`/api/v1/jobs/{id}/${action}`, { params: { path: { id: job.id } } }));
			await invalidateAll();
		});

	/** Confirms an emptied folder, after a scan refused to believe it. */
	const acceptEmpty = (job: Job) =>
		task.run(async () => {
			const params = { path: { id: job.library_id } };
			await ok(api.POST('/api/v1/libraries/{id}/scan', { params, body: { allow_empty: true } }));
			await invalidateAll();
		});

	function summary({ progress: p }: Job): string {
		const parts = [
			p.added && `${count(p.added, 'book')} added`,
			p.updated && `${count(p.updated, 'book')} updated`,
			p.moved && `${count(p.moved, 'book')} moved`,
			p.missing && `${count(p.missing, 'edition')} missing`,
			p.unreadable_files && `${count(p.unreadable_files, 'file')} couldn't be read`,
			p.unreadable_folders && `${count(p.unreadable_folders, 'folder')} couldn't be opened`
		].filter(Boolean);
		return parts.length > 0 ? `${parts.join(', ')}.` : 'No changes.';
	}
</script>

<svelte:head><title>Activity – {instance.name}</title></svelte:head>
<div class="max-w-3xl">
	<h1 class="title-page">Activity</h1>
	{#if task.error}<div class="mt-4"><Notice>{task.error}</Notice></div>{/if}
	{#if data.jobs.length === 0}
		<p class="mt-3 text-soft">Scans appear here once you add a library.</p>
	{/if}
	<ul class="mt-4">
		{#each data.jobs as job, i (job.id)}
			{const unfinished = $derived(['queued', 'running', 'paused'].includes(job.state))}
			<li class="border-b border-line py-5">
				<div class="flex flex-wrap items-start justify-between gap-3">
					<div>
						<h2 class="title-section">{job.library_name}</h2>
						<p class="text-soft">
							<span class={{ 'text-danger': job.state === 'failed' }}>{STATES[job.state]}</span>,
							{when(job.finished_at ?? job.started_at ?? job.created_at)}
						</p>
					</div>
					{#if unfinished}
						<div class="flex gap-3">
							{#if job.state === 'paused'}
								<button class="button" onclick={() => act(job, 'resume')} disabled={task.busy}>
									Resume
								</button>
							{:else}
								<button class="button" onclick={() => act(job, 'pause')} disabled={task.busy}>
									Pause
								</button>
							{/if}
							<button class="button" onclick={() => act(job, 'cancel')} disabled={task.busy}>
								Cancel
							</button>
						</div>
					{/if}
				</div>
				{#if job.state === 'running' && job.progress.found > 0}
					<progress
						class="mt-3 h-2 w-full accent-accent"
						max={job.progress.found}
						value={job.progress.processed}
						aria-label="Scan of {job.library_name}"
					></progress>
					<p class="text-sm text-soft tabular-nums">
						{job.progress.processed.toLocaleString()} of {count(job.progress.found, 'book')}
					</p>
				{:else if job.state === 'running'}
					<p class="mt-2 text-soft">Looking through folders</p>
				{:else if job.state !== 'queued'}
					<p class="mt-2">{summary(job)}</p>
				{/if}
				{#if job.error}
					<div class="mt-3"><Notice>{job.error}</Notice></div>
					{#if i === 0 && job.error.includes('scan again and confirm')}
						<button class="button mt-3" onclick={() => acceptEmpty(job)} disabled={task.busy}>
							I removed the files, scan again
						</button>
					{/if}
				{/if}
			</li>
		{/each}
	</ul>
</div>
