<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto, invalidateAll } from '$app/navigation';
	import { Download, Plus, Upload } from '@lucide/svelte';
	import { api, ok } from '#lib/api/client.ts';
	import Cover from '#lib/components/Cover.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { count } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const manage = $derived(session.user?.can_manage_podcasts ?? false);

	let adding = $state(false);
	let address = $state('');
	let auto = $state(false);
	let keep = $state(3);
	const task = new Task();
	const importing = new Task();
	let file = $state<HTMLInputElement>();

	async function add(event: SubmitEvent) {
		event.preventDefault();
		let id = '';
		const added = await task.run(async () => {
			const body = { feed_url: address.trim(), auto_download: auto, keep: auto ? keep : 0 };
			id = (await ok(api.POST('/api/v1/podcasts', { body }))).id;
		});
		if (!added) return;
		address = '';
		adding = false;
		await goto(`/podcasts/${id}`);
	}

	async function importFile() {
		const chosen = file?.files?.[0];
		if (!chosen) return;
		let said = '';
		const done = await importing.run(async () => {
			if (chosen.size > 1_000_000) throw new Error('That file is larger than 1 MB.');
			const opml = await chosen.text();
			const result = await ok(api.POST('/api/v1/podcasts/opml', { body: { opml } }));
			said = [
				`${count(result.added, 'podcast')} added.`,
				result.already > 0 ? `${count(result.already, 'was', 'were')} here already.` : '',
				result.refused > 0
					? `${count(result.refused, 'address', 'addresses')} can’t be connected to and ${result.refused === 1 ? 'was' : 'were'} left out.`
					: ''
			]
				.filter(Boolean)
				.join(' ');
		});
		if (done) importing.done = said;
		if (file) file.value = '';
		await invalidateAll();
	}

	/** Feeds from an imported list are read one after another. */
	const waiting = $derived(data.podcasts.some((p) => p.refreshed_at == null && !p.last_error));
	$effect(() => {
		if (!waiting) return;
		const timer = setInterval(() => void invalidateAll(), 3000);
		return () => clearInterval(timer);
	});
</script>

<svelte:head><title>Podcasts – {instance.name}</title></svelte:head>

<div class="mb-6 flex flex-wrap items-center gap-3">
	<h1 class="title-page mr-auto">Podcasts</h1>
	{#if manage}
		<button class="button button-main" aria-expanded={adding} onclick={() => (adding = !adding)}>
			<Plus size={16} aria-hidden="true" />Add a podcast
		</button>
		<button class="button" disabled={importing.busy} onclick={() => file?.click()}>
			<Upload size={16} aria-hidden="true" />Import OPML
		</button>
		<input
			bind:this={file}
			type="file"
			accept=".opml,.xml,text/x-opml,text/xml"
			class="hidden"
			aria-label="OPML file"
			onchange={importFile}
		/>
		{#if data.podcasts.length > 0}
			<a class="button" href="/api/v1/podcasts/opml" download="podcasts.opml">
				<Download size={16} aria-hidden="true" />Export OPML
			</a>
		{/if}
	{/if}
</div>

{#if importing.error}<div class="mb-4"><Notice>{importing.error}</Notice></div>{/if}
{#if importing.done}<div class="mb-4"><Notice tone="done">{importing.done}</Notice></div>{/if}

{#if adding}
	<form class="panel mb-6 flex max-w-xl flex-col gap-4 p-4" onsubmit={add}>
		<Field
			label="Feed address"
			hint="The RSS address of the podcast. Its website or your podcast app can show it."
			bind:value={address}
			type="url"
			autocomplete="off"
			autocapitalize="none"
			required
		/>
		<label class="flex min-h-9 items-center gap-3">
			<input type="checkbox" class="size-5 accent-accent" bind:checked={auto} />
			Download new episodes to the server
		</label>
		{#if auto}
			<label class="flex flex-col gap-1.5 font-medium">
				Keep
				<select class="field" bind:value={keep}>
					<option value={1}>The newest episode</option>
					<option value={3}>The newest 3</option>
					<option value={10}>The newest 10</option>
					<option value={25}>The newest 25</option>
					<option value={0}>Every episode</option>
				</select>
			</label>
		{/if}
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		<div class="flex flex-wrap gap-3">
			<button class="button button-main" disabled={task.busy}>
				{task.busy ? 'Reading the feed…' : 'Subscribe'}
			</button>
			<button type="button" class="button" onclick={() => (adding = false)}>Cancel</button>
		</div>
	</form>
{/if}

{#if data.podcasts.length === 0}
	<p class="max-w-lg text-soft">
		{manage
			? 'No podcasts yet. Add one by its feed address, or bring your list from another app as an OPML file.'
			: 'No podcasts yet. Ask the person who runs this server to add one, or to let you.'}
	</p>
{:else}
	<ul
		aria-label="Podcasts"
		class="grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-x-4 gap-y-6"
	>
		{#each data.podcasts as podcast (podcast.id)}
			<li>
				<a href="/podcasts/{podcast.id}" class="group block">
					<span class="block aspect-square overflow-hidden rounded-lg">
						<Cover
							id={podcast.id}
							title={podcast.title}
							author={podcast.author}
							cover={podcast.cover}
							src="/api/v1/podcasts/{podcast.id}/cover?v={podcast.cover?.version}"
						/>
					</span>
					<span class="mt-2 line-clamp-2 leading-snug font-medium group-hover:underline">
						{podcast.title}
					</span>
					<span class="block text-sm text-soft">
						{podcast.refreshed_at == null && !podcast.last_error
							? 'Waiting to be read'
							: count(podcast.episode_count, 'episode')}
					</span>
					{#if podcast.last_error}
						<span class="block text-sm text-warn">Couldn’t be refreshed</span>
					{/if}
				</a>
			</li>
		{/each}
	</ul>
{/if}
