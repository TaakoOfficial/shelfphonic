<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { enabled }: { enabled: boolean } = $props();
	const saving = new Task();

	function change(input: HTMLInputElement) {
		const wanted = input.checked;
		void saving
			.run(
				async () => {
					await ok(api.PUT('/api/v1/metadata', { body: { enabled: wanted } }));
					await invalidateAll();
				},
				wanted ? 'Looking up details is on.' : 'Looking up details is off.'
			)
			// Shows what the server holds, also when saving failed.
			.then(() => (input.checked = enabled));
	}
</script>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Looking up book details</h2>
	<p class="mt-2 text-soft">
		When this is on, people who may edit books can search Open Library, an outside service, from a
		book's edit screen, or <a class="link underline" href="/match">look up many books</a> at once. A search
		sends the book's title and author to it, and nothing about who is searching. Nothing is sent until
		somebody asks.
	</p>
	<label class="mt-3 flex min-h-11 items-center gap-3">
		<input
			type="checkbox"
			class="size-4"
			checked={enabled}
			disabled={saving.busy}
			onchange={(e) => change(e.currentTarget)}
		/>
		Allow searching Open Library
	</label>
	{#if saving.error}<div class="mt-3"><Notice>{saving.error}</Notice></div>{/if}
	{#if saving.done}<div class="mt-3"><Notice tone="done">{saving.done}</Notice></div>{/if}
</section>
