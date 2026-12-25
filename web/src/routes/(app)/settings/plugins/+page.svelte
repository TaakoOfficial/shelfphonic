<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import PluginCard from './PluginCard.svelte';
	import { api, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	let address = $state('');
	const adding = new Task();
	async function add(event: SubmitEvent) {
		event.preventDefault();
		const added = await adding.run(async () => {
			await ok(api.POST('/api/v1/plugins', { body: { address } }));
			await invalidateAll();
		}, 'Read. Look at what it asks for below before approving it.');
		if (added) address = '';
	}
</script>

<svelte:head><title>Plugins – Shelfphonic</title></svelte:head>
<h1 class="title-page">Plugins</h1>
<p class="mt-2 text-soft">
	A plugin is a separate service that you run, or that someone runs for you. It never runs inside
	this server and can't read its files or database: it is sent only what you approve, and can do
	only that. Add only plugins you trust with it.
</p>

<section class="mt-8 border-t border-line pt-6">
	<h2 class="title-section">Add a plugin</h2>
	<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={add}>
		<Field
			label="Plugin address"
			type="url"
			hint="Its description is read from there. Nothing is sent to it until you approve."
			bind:value={address}
			maxlength={2048}
			required
		/>
		{#if adding.error}<Notice>{adding.error}</Notice>{/if}
		{#if adding.done}<Notice tone="done">{adding.done}</Notice>{/if}
		<div><button class="button button-main" disabled={adding.busy}>Read description</button></div>
	</form>
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Installed</h2>
	{#if data.plugins.length === 0}
		<p class="mt-3 text-soft">None.</p>
	{:else}
		<ul class="mt-2" aria-label="Plugins">
			{#each data.plugins as plugin (plugin.id)}
				<PluginCard {plugin} libraries={data.libraries} />
			{/each}
		</ul>
	{/if}
</section>
