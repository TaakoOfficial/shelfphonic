<script lang="ts">
	import type { Plugin } from '#lib/api/client.ts';
	import Field from './Field.svelte';

	interface Props {
		/** The storage plugins that are on. */
		plugins: Plugin[];
		chosen: { plugin: string; folder: string };
		/** Tells this list of fields apart from another on the page. */
		id: string;
	}
	let { plugins, chosen = $bindable(), id }: Props = $props();

	$effect(() => {
		if (!plugins.some((p) => p.id === chosen.plugin)) chosen.plugin = plugins[0]?.id ?? '';
	});
</script>

<div class="flex flex-col gap-1.5">
	<label class="font-medium" for="storage-plugin-{id}">Plugin</label>
	<select id="storage-plugin-{id}" class="field" bind:value={chosen.plugin} required>
		{#each plugins as plugin (plugin.id)}
			<option value={plugin.id}>{plugin.name}</option>
		{/each}
	</select>
</div>
<Field
	label="Folder in the plugin"
	hint="Such as books/audio. Leave it empty for everything the plugin offers."
	bind:value={chosen.folder}
	autocapitalize="none"
	spellcheck={false}
/>
