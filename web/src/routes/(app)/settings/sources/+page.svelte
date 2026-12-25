<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import FolderChoice from './FolderChoice.svelte';
	import SourceSwitch from './SourceSwitch.svelte';

	let { data } = $props();
</script>

<svelte:head><title>Content sources – {instance.name}</title></svelte:head>
<h1 class="title-page">Content sources</h1>
<p class="mt-2 text-soft">
	Outside services that offer free books. All are off until you turn them on. When one is on, you
	and the people you allow under People can search it and <a class="link underline" href="/add">
		add books
	</a>. Your server then connects to it, sending what was typed into the search and which book was
	chosen, and nothing about who is asking.
</p>

<ul class="mt-4" aria-label="Sources">
	{#each data.providers.filter((p) => !p.plugin) as provider (provider.id)}
		<SourceSwitch {provider} />
	{/each}
</ul>
{#if data.providers.some((p) => p.plugin)}
	<p class="mt-3 text-soft">
		Sources that plugins add are turned on and off under
		<a class="link underline" href="/settings/plugins">Plugins</a>.
	</p>
{/if}

<section class="mt-8">
	<h2 class="title-section">Where added books go</h2>
	<p class="mt-2 text-soft">
		Each book gets a new folder of its own, as author and then title. Files that are already there
		are never changed.
	</p>
	{#each data.destinations as destination (destination.library_id)}
		<FolderChoice
			{destination}
			library={data.libraries.find((l) => l.id === destination.library_id)}
		/>
	{:else}
		<p class="mt-3 text-soft">
			There are no libraries yet. <a class="link underline" href="/settings/libraries">Add one</a>
			first.
		</p>
	{/each}
</section>
