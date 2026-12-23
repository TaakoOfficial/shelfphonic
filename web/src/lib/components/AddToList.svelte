<script lang="ts">
	import { ListPlus } from '@lucide/svelte';
	import { api, ok, type List, type WorkDetail } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { work }: { work: WorkDetail } = $props();

	let dialog: HTMLDialogElement;
	const id = $props.id();
	const task = new Task();
	let lists = $state.raw<List[] | null>(null);
	let name = $state('');
	let kind = $state<List['kind']>('playlist');

	// A list holds the book once, as its audiobook if it has one.
	const edition = $derived(
		(work.editions.find((e) => e.kind === 'audiobook') ?? work.editions[0])?.id
	);
	const held = (list: List) =>
		list.edition_ids.filter((entry) => work.editions.some((e) => e.id === entry));
	const shown = $derived(
		(lists ?? []).filter((l) => l.kind === 'playlist' || session.user?.can_edit)
	);

	async function load() {
		const query = { library: work.library_id };
		lists = await ok(api.GET('/api/v1/lists', { params: { query } }));
	}

	function open() {
		lists = null;
		name = '';
		dialog.showModal();
		void task.run(load);
	}

	async function set(list: List, box: HTMLInputElement) {
		const wanted = box.checked;
		const done = await task.run(
			async () => {
				if (wanted && edition) {
					const params = { path: { id: list.id } };
					const body = { edition_ids: [edition] };
					await ok(api.POST('/api/v1/lists/{id}/items', { params, body }));
				} else {
					for (const entry of held(list)) {
						const params = { path: { id: list.id, edition: entry } };
						await ok(api.DELETE('/api/v1/lists/{id}/items/{edition}', { params }));
					}
				}
				await load();
			},
			wanted ? `Added to ${list.name}.` : `Taken off ${list.name}.`
		);
		if (!done) box.checked = !wanted;
	}

	async function create(event: SubmitEvent) {
		event.preventDefault();
		if (!edition) return;
		const body = { kind, library_id: work.library_id, name, edition_ids: [edition] };
		const made = await task.run(async () => {
			await ok(api.POST('/api/v1/lists', { body }));
			await load();
		}, `Added to ${name.trim()}.`);
		if (made) name = '';
	}
</script>

<button class="button" onclick={open}>
	<ListPlus size={16} aria-hidden="true" />Add to a list
</button>

<dialog
	bind:this={dialog}
	aria-labelledby={id}
	class="m-auto w-full max-w-md rounded-md border border-line bg-raised p-6 text-ink backdrop:bg-black/60"
>
	<h2 {id} class="title-section">Add to a list</h2>
	{#if shown.length > 0}
		<ul class="mt-3 max-h-64 overflow-y-auto">
			{#each shown as list (list.id)}
				<li>
					<label class="flex min-h-11 items-center gap-3">
						<input
							type="checkbox"
							class="size-5 shrink-0 accent-accent"
							checked={held(list).length > 0}
							onchange={(e) => set(list, e.currentTarget)}
						/>
						<span class="min-w-0 break-words">
							{list.name}
							{#if list.kind === 'collection'}<span class="text-sm text-soft">
									(collection)
								</span>{/if}
						</span>
					</label>
				</li>
			{/each}
		</ul>
	{/if}

	<form class="mt-4 flex flex-col gap-3 border-t border-line pt-4" onsubmit={create}>
		<Field label="New list" bind:value={name} required maxlength={200} />
		{#if session.user?.can_edit}
			<div class="flex flex-col gap-1.5">
				<label for="{id}-kind" class="font-medium">Who sees it</label>
				<select id="{id}-kind" class="field" bind:value={kind}>
					<option value="playlist">Only me (playlist)</option>
					<option value="collection">Everyone with this library (collection)</option>
				</select>
			</div>
		{/if}
		<button class="button self-start" disabled={task.busy}>Create and add</button>
	</form>

	{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
	<p class="mt-2 min-h-6 text-sm text-soft" role="status">{task.done}</p>

	<form method="dialog" class="mt-2 flex justify-end">
		<button class="button button-main">Done</button>
	</form>
</dialog>
