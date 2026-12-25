<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, upload, type ImportReport } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';
	import Report from './Report.svelte';

	let { data } = $props();
	let files = $state<FileList>();
	let report = $state.raw<ImportReport>();
	/** For each person in the backup: "create", "skip", or the account to add to. */
	let choices = $state<Record<string, string>>({});
	const task = new Task();
	let summary = $state<HTMLElement>();

	const body = () => ({
		people: Object.entries(choices).map(([source_id, choice]) =>
			choice === 'create' || choice === 'skip'
				? { source_id, action: choice as 'create' | 'skip' }
				: { source_id, action: 'link' as const, user_id: choice }
		)
	});

	async function check(event: SubmitEvent) {
		event.preventDefault();
		const file = files?.[0];
		if (!file) return;
		await task.run(async () => {
			report = await upload<ImportReport>('/api/v1/imports/audiobookshelf', file);
			choices = {};
		});
		summary?.focus();
	}

	const path = (id: string) => ({ params: { path: { id } } });

	async function choose(source: string, choice: string) {
		const id = report?.id;
		if (!id) return;
		choices[source] = choice;
		await task.run(async () => {
			report = await ok(
				api.POST('/api/v1/imports/audiobookshelf/{id}/preview', { ...path(id), body: body() })
			);
		});
	}

	async function start() {
		const id = report?.id;
		if (!id) return;
		await task.run(async () => {
			report = await ok(
				api.POST('/api/v1/imports/audiobookshelf/{id}/apply', { ...path(id), body: body() })
			);
			await invalidateAll();
		});
		summary?.focus();
	}

	async function discard() {
		const id = report?.id;
		if (!id) return;
		await task.run(async () => {
			await ok(api.DELETE('/api/v1/imports/audiobookshelf/{id}', path(id)));
			report = undefined;
		});
	}

	const receiving = $derived(report?.people.filter((p) => p.action !== 'skip') ?? []);
</script>

<svelte:head><title>Import – {instance.name}</title></svelte:head>
<h1 class="title-page">Import from Audiobookshelf</h1>

{#if !report}
	<p class="mt-3 text-soft">
		Brings over people, their place in each audiobook, bookmarks and listening history. You see what
		would happen before anything changes, and your Audiobookshelf server isn't touched.
	</p>
	{#if data.libraries.length === 0}
		<div class="mt-4">
			<Notice>
				<a class="link" href="/settings/libraries">Add your libraries</a> first. The import recognises
				books that are already here.
			</Notice>
		</div>
	{/if}
	<form class="mt-6 flex max-w-md flex-col gap-4" onsubmit={check}>
		<div class="flex flex-col gap-1.5">
			<label for="backup" class="font-medium">Backup file</label>
			<input
				id="backup"
				type="file"
				class="field"
				aria-describedby="backup-hint"
				bind:files
				required
			/>
			<p id="backup-hint" class="text-sm text-soft">
				In Audiobookshelf, open Settings, then Backups. Create a backup and download it. Its name
				ends in .audiobookshelf.
			</p>
		</div>
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		<button class="button button-main self-start" disabled={task.busy}>
			{task.busy ? 'Checking the backup…' : 'Check the backup'}
		</button>
	</form>
{:else}
	<p class="mt-3 text-soft outline-none" bind:this={summary} tabindex="-1" role="status">
		{#if report.applied}
			The import is finished. This is what it did.
		{:else}
			Nothing has been imported yet. This is what the import will do.
		{/if}
	</p>
	<Report {report} users={data.users} {choices} {choose} busy={task.busy} />
	{#if task.error}<div class="mt-6"><Notice>{task.error}</Notice></div>{/if}
	<div class="mt-6 flex flex-wrap gap-3">
		{#if report.applied}
			<a class="button button-main" href="/settings/people">See people</a>
			<button class="button" onclick={() => (report = undefined)}>Import another backup</button>
		{:else}
			<button
				class="button button-main"
				onclick={start}
				disabled={task.busy || receiving.length === 0}
			>
				Import
			</button>
			<button class="button" onclick={discard} disabled={task.busy}>Cancel</button>
		{/if}
	</div>
{/if}
