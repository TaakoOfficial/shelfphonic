<script lang="ts">
	import { tick } from 'svelte';
	import { instance } from '#lib/instance.svelte.ts';
	import { ArrowDown, ArrowLeft, ArrowUp, Download, Plus, Trash2 } from '@lucide/svelte';
	import { api, ok, type AudioJob, type AudiobookView } from '#lib/api/client.ts';
	import { drafts, editableTime, moved, toChapters, type Draft } from '#lib/audiobook.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { bytes, count, duration } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	/** Loaded with the page, and again while a job runs. */
	let view = $derived<AudiobookView>(data.view);
	const path = $derived({ id: view.edition_id });
	const unfinished = (job: AudioJob) => job.state === 'queued' || job.state === 'running';
	const busy = $derived(view.jobs.some(unfinished));

	// Fields follow the server when what it holds changes, and keep what is typed otherwise.
	let chapters = $state<Draft[]>([]);
	let savedChapters = '';
	$effect.pre(() => {
		const now = JSON.stringify([view.edition_id, view.chapters]);
		if (now === savedChapters) return;
		savedChapters = now;
		chapters = drafts(view.chapters, view.duration_ms);
	});
	let tracks = $state<AudiobookView['files']>([]);
	let savedTracks = '';
	$effect.pre(() => {
		const now = JSON.stringify([view.edition_id, view.files.map((f) => f.id)]);
		if (now === savedTracks) return;
		savedTracks = now;
		tracks = view.files;
	});
	const reordered = $derived(tracks.some((file, i) => file.id !== view.files[i]?.id));

	async function reload() {
		view = await ok(api.GET('/api/v1/editions/{id}/audio', { params: { path } }));
	}

	$effect(() => {
		if (!busy) return;
		let waiting = false;
		const timer = setInterval(async () => {
			if (waiting) return;
			waiting = true;
			// A lost reply is made up for by the next one.
			await reload().catch(() => {});
			waiting = false;
		}, 1000);
		return () => clearInterval(timer);
	});

	const editing = new Task();
	const saveChapters = () =>
		editing.run(async () => {
			const read = toChapters(chapters);
			if ('error' in read) throw new Error(read.error);
			const params = { path };
			view = await ok(api.PUT('/api/v1/editions/{id}/chapters', { params, body: read }));
		}, 'Chapters saved.');

	const ordering = new Task();
	const saveOrder = () =>
		ordering.run(async () => {
			const body = { file_ids: tracks.map((file) => file.id) };
			view = await ok(api.PUT('/api/v1/editions/{id}/track-order', { params: { path }, body }));
		}, 'Track order saved.');

	const working = new Task();
	let normalise = $state(false);
	let bitrate = $state('');
	const start = (body: { kind: AudioJob['kind']; normalise?: boolean; bitrate_kbps?: number }) =>
		working.run(async () => {
			await ok(api.POST('/api/v1/editions/{id}/audio-jobs', { params: { path }, body }));
			await reload();
		});
	const cancel = (job: AudioJob) =>
		working.run(async () => {
			const params = { path: { id: job.id } };
			await ok(api.POST('/api/v1/audio-jobs/{id}/cancel', { params }));
			await reload();
		});

	const labels: Record<AudioJob['kind'], string> = {
		combine: 'Combine into one M4B',
		embed: 'Write details into copies',
		check: 'Check the files',
		restore_chapters: 'Restore chapters from the files',
		restore_tracks: 'Restore track order from the files'
	};
	const states: Record<AudioJob['state'], string> = {
		queued: 'Waiting',
		running: 'Working',
		paused: 'Paused',
		completed: 'Done',
		failed: 'Failed',
		cancelled: 'Cancelled'
	};

	let deleting = $state<AudioJob>();
	let confirmDelete: ReturnType<typeof Confirm>;
	async function askDelete(job: AudioJob) {
		deleting = job;
		await tick();
		confirmDelete.open();
	}
	const deleteFiles = () => {
		const job = deleting;
		if (!job) return;
		void working.run(async () => {
			const params = { path: { id: job.id } };
			await ok(api.DELETE('/api/v1/audio-jobs/{id}/files', { params }));
			await reload();
		});
	};

	let restoreChapters: ReturnType<typeof Confirm>;
	let restoreTracks: ReturnType<typeof Confirm>;

	function addChapter() {
		const last = view.chapters.at(-1);
		const at = last ? Math.min(last.start_ms + 1000, view.duration_ms - 1) : 0;
		chapters.push({ title: `Chapter ${chapters.length + 1}`, start: editableTime(at), end: '' });
	}
</script>

<svelte:head><title>Audiobook tools: {view.title} – {instance.name}</title></svelte:head>

<div class="mx-auto max-w-3xl min-w-0">
	<a class="link inline-flex min-h-11 items-center gap-2" href="/book/{view.work_id}">
		<ArrowLeft size={16} aria-hidden="true" />Back to the book
	</a>
	<h1 class="title-page">Audiobook tools</h1>
	<p class="mt-1 break-words text-soft">
		{view.title} · {count(view.files.length, 'file')} · {duration(view.duration_ms)}
	</p>
	<p class="mt-3">
		Your original files are only read, never changed or removed. Edits here are kept by the server,
		and new files are written to a folder of their own.
	</p>
	{#if !view.present}
		<p class="mt-3 text-warn">These files are no longer where they were.</p>
	{/if}

	<section class="mt-8 border-t border-line pt-6" aria-labelledby="report">
		<h2 id="report" class="title-section">Report</h2>
		{#if view.issues.length === 0}
			<p class="mt-2">Nothing looks wrong.</p>
		{:else}
			<ul class="mt-2 list-disc pl-5">
				{#each view.issues as issue, i (i)}
					<li class="break-words">{issue.message}</li>
				{/each}
			</ul>
		{/if}
		<p class="mt-2 text-sm text-soft">
			A thorough check reads every file to the end, to find damage and exact doubles.
		</p>
		<button
			class="button mt-3"
			disabled={busy || working.busy || !view.present}
			onclick={() => start({ kind: 'check' })}
		>
			Check the files
		</button>
	</section>

	<section class="mt-8 border-t border-line pt-6" aria-labelledby="chapters">
		<h2 id="chapters" class="title-section">Chapters</h2>
		<p class="mt-2 text-sm text-soft">
			Times are from the start of the book, such as 1:02:03. Leave an end empty to run up to the
			next chapter.
			{#if view.chapters_locked}
				These were edited by hand, so scans leave them alone.
			{/if}
		</p>
		<form
			class="mt-3"
			onsubmit={(event) => {
				event.preventDefault();
				void saveChapters();
			}}
		>
			<ol>
				{#each chapters as chapter, i (i)}
					<li class="border-b border-line py-3">
						<fieldset class="flex flex-wrap items-end gap-2">
							<legend class="sr-only">Chapter {i + 1}</legend>
							<label class="flex min-w-0 grow basis-48 flex-col gap-1">
								<span class="text-sm text-soft">Name of chapter {i + 1}</span>
								<input class="field" bind:value={chapter.title} maxlength="500" required />
							</label>
							<label class="flex w-28 flex-col gap-1">
								<span class="text-sm text-soft">Starts</span>
								<input class="field tabular-nums" bind:value={chapter.start} required />
							</label>
							<label class="flex w-28 flex-col gap-1">
								<span class="text-sm text-soft">Ends</span>
								<input class="field tabular-nums" bind:value={chapter.end} />
							</label>
							<button
								type="button"
								class="button button-danger"
								aria-label="Remove chapter {i + 1}"
								onclick={() => chapters.splice(i, 1)}
							>
								<Trash2 size={16} aria-hidden="true" />
							</button>
						</fieldset>
					</li>
				{/each}
			</ol>
			<div class="mt-4 flex flex-wrap gap-3">
				<button type="button" class="button" onclick={addChapter}>
					<Plus size={16} aria-hidden="true" />Add chapter
				</button>
				<button class="button button-main" disabled={editing.busy}>Save chapters</button>
				<button
					type="button"
					class="button"
					disabled={busy || !view.present}
					onclick={() => restoreChapters.open()}
				>
					Restore from the files
				</button>
			</div>
			{#if editing.error}<div class="mt-3"><Notice>{editing.error}</Notice></div>{/if}
			{#if editing.done}<div class="mt-3"><Notice tone="done">{editing.done}</Notice></div>{/if}
		</form>
	</section>

	{#if view.files.length > 1}
		<section class="mt-8 border-t border-line pt-6" aria-labelledby="tracks">
			<h2 id="tracks" class="title-section">Track order</h2>
			<p class="mt-2 text-sm text-soft">
				Chapters move with their tracks. Saved places are times in the book, so they may point
				elsewhere after a change.
				{#if view.track_order_locked}This order was chosen by hand, so scans keep it.{/if}
			</p>
			<ol class="mt-3">
				{#each tracks as file, i (file.id)}
					<li class="flex items-center gap-2 border-b border-line py-2">
						<span class="w-8 shrink-0 text-soft tabular-nums">{i + 1}</span>
						<span class="min-w-0 grow break-words">{file.name}</span>
						<button
							class="button shrink-0 px-3"
							aria-label="Move {file.name} up"
							disabled={i === 0}
							onclick={() => (tracks = moved(tracks, i, -1))}
						>
							<ArrowUp size={16} aria-hidden="true" />
						</button>
						<button
							class="button shrink-0 px-3"
							aria-label="Move {file.name} down"
							disabled={i === tracks.length - 1}
							onclick={() => (tracks = moved(tracks, i, 1))}
						>
							<ArrowDown size={16} aria-hidden="true" />
						</button>
					</li>
				{/each}
			</ol>
			<div class="mt-4 flex flex-wrap gap-3">
				<button
					class="button button-main"
					disabled={!reordered || ordering.busy}
					onclick={saveOrder}
				>
					Save order
				</button>
				<button
					class="button"
					disabled={busy || !view.present}
					onclick={() => restoreTracks.open()}
				>
					Restore from the files
				</button>
			</div>
			{#if ordering.error}<div class="mt-3"><Notice>{ordering.error}</Notice></div>{/if}
			{#if ordering.done}<div class="mt-3"><Notice tone="done">{ordering.done}</Notice></div>{/if}
		</section>
	{/if}

	<section class="mt-8 border-t border-line pt-6" aria-labelledby="files">
		<h2 id="files" class="title-section">New files</h2>
		<p class="mt-2 text-sm text-soft">
			Both use the details, chapters and cover shown for this book. Save your edits first.
			{#if view.output_folder}
				They are written below <span class="break-all">{view.output_folder}</span> on the server.
			{/if}
		</p>
		<fieldset class="mt-4 flex flex-col gap-3">
			<legend class="font-medium">One M4B file</legend>
			<label class="mt-2 flex min-h-11 items-center gap-3">
				<input type="checkbox" class="size-5" bind:checked={normalise} />
				Even out the loudness
			</label>
			<label class="flex max-w-xs flex-col gap-1">
				<span>Quality</span>
				<select class="field" bind:value={bitrate}>
					<option value="">Standard (64 kbit/s for each channel)</option>
					<option value="48">Smaller (48 kbit/s)</option>
					<option value="96">Better (96 kbit/s)</option>
					<option value="192">Best (192 kbit/s)</option>
				</select>
			</label>
			<div>
				<button
					class="button button-main"
					disabled={busy || working.busy || !view.present}
					onclick={() =>
						start({ kind: 'combine', normalise, bitrate_kbps: Number(bitrate) || undefined })}
				>
					Combine into one M4B
				</button>
			</div>
		</fieldset>
		<div class="mt-5">
			<p class="text-sm text-soft">
				Or copy each track as it is, with the details, chapters and cover written into the copy.
			</p>
			<button
				class="button mt-2"
				disabled={busy || working.busy || !view.present}
				onclick={() => start({ kind: 'embed' })}
			>
				Write details into copies
			</button>
		</div>
		{#if working.error}<div class="mt-3"><Notice>{working.error}</Notice></div>{/if}
	</section>

	{#if view.jobs.length > 0}
		<section class="mt-8 border-t border-line pt-6" aria-labelledby="jobs">
			<h2 id="jobs" class="title-section">Recent work</h2>
			<ul class="mt-2">
				{#each view.jobs as job (job.id)}
					<li class="border-b border-line py-3">
						<div class="flex flex-wrap items-center justify-between gap-2">
							<span>
								<span class="font-medium">{labels[job.kind]}</span>:
								<span role="status">{states[job.state]}</span>
							</span>
							{#if unfinished(job)}
								<button class="button" disabled={working.busy} onclick={() => cancel(job)}>
									Cancel
								</button>
							{/if}
						</div>
						{#if unfinished(job)}
							<progress
								class="mt-2 w-full"
								max="1000"
								value={job.progress}
								aria-label="{labels[job.kind]}, {Math.round(job.progress / 10)}% done"
							></progress>
						{/if}
						{#if job.error}<p class="mt-1 break-words text-danger">{job.error}</p>{/if}
						{#if job.files.length > 0}
							<ul class="mt-1">
								{#each job.files as file, i (i)}
									<li class="flex items-center justify-between gap-3">
										<span class="min-w-0 break-words">{file.name}</span>
										<span class="flex shrink-0 items-center gap-2 text-soft tabular-nums">
											{bytes(file.size)}
											{#if session.user?.can_download}
												<a
													class="grid size-11 place-items-center hover:text-ink"
													href="/api/v1/audio-jobs/{job.id}/files/{i}"
													download={file.name}
													aria-label="Download {file.name}"
												>
													<Download size={18} />
												</a>
											{/if}
										</span>
									</li>
								{/each}
							</ul>
							<button
								class="button button-danger mt-2"
								aria-label="Delete these files: {labels[job.kind]}"
								disabled={working.busy}
								onclick={() => askDelete(job)}
							>
								Delete these files
							</button>
						{/if}
					</li>
				{/each}
			</ul>
		</section>
	{/if}
</div>

<Confirm
	bind:this={confirmDelete}
	title="Delete these files?"
	body="The files this work made are deleted from the server. Your original files are not touched."
	action="Delete"
	onconfirm={deleteFiles}
/>
<Confirm
	bind:this={restoreChapters}
	title="Restore chapters?"
	body="The chapters you edited are replaced by those in the files."
	action="Restore"
	onconfirm={() => start({ kind: 'restore_chapters' })}
/>
<Confirm
	bind:this={restoreTracks}
	title="Restore track order?"
	body="The order you chose is replaced by the one the track numbers or file names give."
	action="Restore"
	onconfirm={() => start({ kind: 'restore_tracks' })}
/>
