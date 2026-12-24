<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type ContentProvider } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { provider }: { provider: ContentProvider } = $props();
	const saving = new Task();

	function change(input: HTMLInputElement) {
		const enabled = input.checked;
		const params = { path: { id: provider.id } };
		void saving
			.run(async () => {
				await ok(api.PUT('/api/v1/content/providers/{id}', { params, body: { enabled } }));
				await invalidateAll();
			})
			// Shows what the server holds, also when saving failed.
			.then(() => (input.checked = provider.enabled));
	}
</script>

<li class="border-b border-line py-3">
	<label class="flex min-h-11 items-center gap-3 font-medium">
		<input
			type="checkbox"
			class="size-5 accent-accent"
			checked={provider.enabled}
			disabled={saving.busy}
			onchange={(e) => change(e.currentTarget)}
		/>
		{provider.name} ({provider.kind})
	</label>
	<p class="text-sm text-soft">{provider.note}</p>
	{#if saving.error}<div class="mt-2"><Notice>{saving.error}</Notice></div>{/if}
</li>
