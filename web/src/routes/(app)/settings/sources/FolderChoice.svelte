<script lang="ts">
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type Destination, type Library } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { destination, library }: { destination: Destination; library?: Library } = $props();
	let folder = $state(untrack(() => destination.folder ?? ''));
	const saving = new Task();
	const existing = $derived(
		(library?.locations ?? []).filter((l) => l.kind === 'local').map((l) => l.path)
	);

	async function save(event: SubmitEvent) {
		event.preventDefault();
		const wanted = folder.trim();
		const params = { path: { library_id: destination.library_id } };
		await saving.run(
			async () => {
				await ok(
					api.PUT('/api/v1/content/destinations/{library_id}', {
						params,
						body: { folder: wanted || null }
					})
				);
				await invalidateAll();
				folder = destination.folder ?? '';
			},
			wanted ? 'Saved.' : 'Books can no longer be added to this library.'
		);
	}
</script>

<form class="mt-4 flex max-w-xl flex-col gap-2" onsubmit={save}>
	<Field
		label="Folder for added books in {destination.library_name}"
		hint={existing.length
			? `One of its folders (${existing.join(', ')}), one inside them, or a separate folder, which becomes part of the library. Empty for none.`
			: 'A folder on this server, which becomes part of the library. Empty for none.'}
		bind:value={folder}
		autocapitalize="none"
		spellcheck={false}
	/>
	{#if saving.error}<Notice>{saving.error}</Notice>{/if}
	{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
	<button
		class="button self-start"
		disabled={saving.busy}
		aria-label="Save the folder for {destination.library_name}"
	>
		Save
	</button>
</form>
