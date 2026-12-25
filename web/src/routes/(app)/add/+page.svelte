<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { invalidateAll } from '$app/navigation';
	import { page } from '$app/state';
	import { api, ok, type QueuedBook } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { bytes } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import SourceSearch from './SourceSearch.svelte';

	let { data } = $props();
	const admin = $derived(session.user?.role === 'admin');
	const sources = $derived(data.providers.filter((p) => p.enabled));
	const libraries = $derived(data.destinations.filter((d) => d.ready));
	// Arriving from a request: what to look for, and in which kind of source.
	const find = $derived(page.url.searchParams.get('find') ?? '');
	const kind = $derived(page.url.searchParams.get('kind'));
	let chosen = $state('');
	let target = $state('');
	const source = $derived(
		sources.find((s) => s.id === chosen) ?? sources.find((s) => s.kind === `${kind}s`) ?? sources[0]
	);
	const library = $derived(libraries.find((l) => l.library_id === target) ?? libraries[0]);

	const running = (d: QueuedBook) => d.state === 'queued' || d.state === 'downloading';
	const taken = $derived(
		new Set(
			data.downloads
				.filter((d) => running(d) || d.state === 'done')
				.map((d) => `${d.provider} ${d.item_id} ${d.library_id}`)
		)
	);
	const busy = $derived(data.downloads.some(running));
	$effect(() => {
		if (!busy) return;
		const timer = setInterval(() => void invalidateAll(), 1500);
		return () => clearInterval(timer);
	});

	const dismissing = new Task();
	async function dismiss(id: string) {
		await dismissing.run(async () => {
			await ok(api.DELETE('/api/v1/content/downloads/{id}', { params: { path: { id } } }));
		});
		await invalidateAll();
	}

	function status(d: QueuedBook) {
		if (d.state === 'queued') return 'Waiting';
		if (d.state === 'done') return `Added to ${d.library_name}`;
		if (d.state === 'cancelled') return 'Cancelled';
		if (d.state === 'failed') return 'Not added';
		const files = d.files_total > 1 ? `, file ${d.files_done + 1} of ${d.files_total}` : '';
		return `Downloading to ${d.library_name}: ${bytes(d.bytes)}${files}`;
	}
</script>

<svelte:head><title>Add books – {instance.name}</title></svelte:head>
<h1 class="title-page">Add books</h1>

{#if sources.length === 0}
	<p class="mt-4 max-w-lg text-soft">
		{#if admin}
			No source of free books is on. Turn one on in
			<a class="link underline" href="/settings/sources">Settings, under Content sources</a>.
		{:else}
			No source of free books is on. Ask the person who runs this server to turn one on.
		{/if}
	</p>
{:else}
	{#if libraries.length === 0}
		<div class="mt-4 max-w-2xl">
			<Notice>
				{#if admin}
					No library has a folder for added books. Choose one in
					<a class="link underline" href="/settings/sources">Settings, under Content sources</a>.
				{:else}
					None of your libraries takes added books. Ask the person who runs this server.
				{/if}
			</Notice>
		</div>
	{/if}
	<div class="mt-4 flex max-w-2xl flex-wrap gap-3">
		<label class="flex min-w-48 flex-1 flex-col gap-1.5 font-medium">
			Source
			<select class="field" bind:value={() => source?.id ?? '', (v) => (chosen = v)}>
				{#each sources as option (option.id)}
					<option value={option.id}>{option.name} ({option.kind})</option>
				{/each}
			</select>
		</label>
		{#if libraries.length > 0}
			<label class="flex min-w-48 flex-1 flex-col gap-1.5 font-medium">
				Add to
				<select class="field" bind:value={() => library?.library_id ?? '', (v) => (target = v)}>
					{#each libraries as option (option.library_id)}
						<option value={option.library_id}>{option.library_name}</option>
					{/each}
				</select>
			</label>
		{/if}
	</div>
	{#if source}
		{#key source.id}
			<SourceSearch provider={source} library={library?.library_id ?? ''} {taken} {find} />
		{/key}
	{/if}
{/if}

{#if data.downloads.length > 0}
	<section class="mt-10 max-w-3xl border-t border-line pt-6">
		<h2 class="title-section">{admin ? 'Added by everyone' : 'Added by you'}</h2>
		{#if dismissing.error}<div class="mt-3"><Notice>{dismissing.error}</Notice></div>{/if}
		<ul class="mt-2" aria-label="Added books">
			{#each data.downloads as d (d.id)}
				<li class="flex flex-wrap items-start gap-3 border-b border-line py-3">
					<div class="min-w-48 flex-1">
						<p class="font-medium">{d.title}</p>
						<p class="text-sm text-soft">
							{[d.authors, admin ? d.requested_by : ''].filter(Boolean).join(' · ')}
						</p>
						<p class="text-sm" role="status">{status(d)}</p>
						{#if d.state === 'downloading' && d.files_total > 1}
							<div
								class="progress-line mt-1.5"
								role="progressbar"
								aria-label="Files fetched of {d.title}"
								aria-valuemin={0}
								aria-valuemax={d.files_total}
								aria-valuenow={d.files_done}
							>
								<span style="width: {(100 * d.files_done) / d.files_total}%"></span>
							</div>
						{/if}
						{#if d.error}<div class="mt-2"><Notice>{d.error}</Notice></div>{/if}
					</div>
					<button
						class="button"
						disabled={dismissing.busy}
						aria-label="{running(d) ? 'Cancel' : 'Clear'} {d.title}"
						onclick={() => dismiss(d.id)}
					>
						{running(d) ? 'Cancel' : 'Clear'}
					</button>
				</li>
			{/each}
		</ul>
	</section>
{/if}
