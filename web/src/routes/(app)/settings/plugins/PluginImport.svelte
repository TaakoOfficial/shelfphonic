<script lang="ts">
	/** Has a plugin read a list of books, shows what is here, and makes a playlist of it. */
	import {
		api,
		ok,
		upload,
		type ImportPreview,
		type Library,
		type Plugin
	} from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { plugin, libraries }: { plugin: Plugin; libraries: Library[] } = $props();

	let file = $state<File>();
	let preview = $state<ImportPreview>();
	const reading = new Task();
	const making = new Task();
	let made = $state<{ id: string; name: string }[]>([]);

	async function read(event: SubmitEvent) {
		event.preventDefault();
		const chosen = file;
		if (!chosen) return;
		preview = undefined;
		made = [];
		await reading.run(async () => {
			const name = encodeURIComponent(chosen.name);
			preview = await upload<ImportPreview>(
				`/api/v1/plugins/${plugin.id}/import?file_name=${name}`,
				chosen
			);
		});
	}

	const found = $derived(preview?.books.flatMap((book) => (book.found ? [book.found] : [])) ?? []);
	const missing = $derived(preview?.books.filter((book) => !book.found) ?? []);
	/** A list belongs to one library, so what was found is offered library by library. */
	const byLibrary = $derived(
		libraries
			.map((library) => ({
				library,
				editions: [
					...new Set(found.filter((f) => f.library_id === library.id).map((f) => f.edition_id))
				]
			}))
			.filter((group) => group.editions.length > 0)
	);

	const make = (library: Library, editions: string[]) =>
		making.run(async () => {
			const list = await ok(
				api.POST('/api/v1/lists', {
					body: {
						kind: 'playlist',
						library_id: library.id,
						name: preview?.name ?? plugin.name,
						edition_ids: editions
					}
				})
			);
			made = [...made, { id: list.id, name: library.name }];
		});
</script>

<div class="mt-5">
	<h4 class="font-medium">Import a list of books</h4>
	<p class="text-sm text-soft">
		The file is sent to {plugin.name}. Nothing changes until you make a playlist of what is found.
	</p>
	<form class="mt-2 flex flex-wrap items-end gap-3" onsubmit={read}>
		<label class="flex flex-col gap-1.5 text-sm font-medium">
			File for {plugin.name}
			<input
				type="file"
				class="field font-normal"
				required
				onchange={(e) => (file = e.currentTarget.files?.[0])}
			/>
		</label>
		<button class="button" disabled={reading.busy}>Read file</button>
	</form>
	{#if reading.busy}<p class="mt-2 text-soft" role="status">Reading…</p>{/if}
	{#if reading.error}<div class="mt-3"><Notice>{reading.error}</Notice></div>{/if}
	{#if preview}
		<p class="mt-3" role="status">
			{preview.name}: {found.length} of {preview.books.length} books are here.
		</p>
		{#if making.error}<div class="mt-2"><Notice>{making.error}</Notice></div>{/if}
		<div class="mt-2 flex flex-wrap gap-2">
			{#each byLibrary as { library, editions } (library.id)}
				{const done = $derived(made.find((m) => m.name === library.name))}
				{#if done}
					<a class="link underline" href="/lists/{done.id}">Open the playlist in {library.name}</a>
				{:else}
					<button class="button" disabled={making.busy} onclick={() => make(library, editions)}>
						Make a playlist in {library.name} ({editions.length})
					</button>
				{/if}
			{/each}
		</div>
		{#if missing.length > 0}
			<details class="mt-3">
				<summary class="cursor-pointer text-sm font-medium">Not found ({missing.length})</summary>
				<ul class="mt-1 list-disc pl-5 text-sm">
					{#each missing as book, i (i)}
						<li class="break-words">
							{[book.title, book.authors.join(', ')].filter(Boolean).join(' — ')}
						</li>
					{/each}
				</ul>
			</details>
		{/if}
	{/if}
</div>
