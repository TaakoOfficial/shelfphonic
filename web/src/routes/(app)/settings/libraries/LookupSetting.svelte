<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type SourceSetting } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { sources }: { sources: SourceSetting[] } = $props();
	const saving = new Task();

	const ABOUT: Record<SourceSetting['id'], string> = {
		openlibrary: 'Run by the Internet Archive. Gives covers. No age ratings.',
		dnb: 'The German National Library. Mostly German-language books. Gives the publisher’s recommended age where it has one. No covers or descriptions.',
		loc: 'The US Library of Congress catalogue. Gives an intended age for some children’s books. No covers. Slow: ten searches a minute.'
	};

	function change(input: HTMLInputElement, source: SourceSetting) {
		const wanted = input.checked;
		void saving
			.run(
				async () => {
					const body = { source: source.id, enabled: wanted };
					await ok(api.PUT('/api/v1/metadata', { body }));
					await invalidateAll();
				},
				wanted ? `Searching ${source.name} is on.` : `Searching ${source.name} is off.`
			)
			// Shows what the server holds, also when saving failed.
			.then(() => (input.checked = sources.find((s) => s.id === source.id)?.enabled ?? false));
	}
</script>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Looking up book details</h2>
	<p class="mt-2 text-soft">
		People who may edit books can search the sources you turn on, from a book's edit screen, or
		<a class="link underline" href="/match">look up many books</a> at once. A search sends the book's
		title and author to the chosen source, and nothing about who is searching. Nothing is sent until somebody
		asks.
	</p>
	<ul class="mt-3">
		{#each sources as source (source.id)}
			<li>
				<label class="flex min-h-11 items-center gap-3">
					<input
						type="checkbox"
						class="size-4"
						checked={source.enabled}
						disabled={saving.busy}
						aria-describedby="about-{source.id}"
						onchange={(e) => change(e.currentTarget, source)}
					/>
					Allow searching {source.name}
				</label>
				<p id="about-{source.id}" class="ml-7 text-sm text-soft">{ABOUT[source.id]}</p>
			</li>
		{/each}
	</ul>
	{#if saving.error}<div class="mt-3"><Notice>{saving.error}</Notice></div>{/if}
	{#if saving.done}<div class="mt-3"><Notice tone="done">{saving.done}</Notice></div>{/if}
</section>
