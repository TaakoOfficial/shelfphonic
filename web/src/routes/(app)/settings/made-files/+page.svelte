<script lang="ts">
	import { tick } from 'svelte';
	import { api, ok, type MadeFiles } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { bytes, count } from '#lib/format.ts';
	import { instance } from '#lib/instance.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	let made = $derived<MadeFiles>(data.made);

	const removing = new Task();
	let chosen = $state('');
	let confirm: Confirm;
	async function ask(folder: string) {
		chosen = folder;
		await tick();
		confirm.open();
	}
	const remove = () => {
		const folder = chosen;
		void removing.run(async () => {
			made = await ok(api.DELETE('/api/v1/made-files', { params: { query: { folder } } }));
		}, 'Deleted.');
	};
</script>

<svelte:head><title>Made files – {instance.name}</title></svelte:head>

<h1 class="title-page">Made files</h1>
<p class="mt-2">
	New files that the audiobook tools have written below
	<span class="break-all">{made.output_folder}</span>. Your libraries' own files are not listed
	here.
</p>
<p class="mt-2 font-medium">
	{bytes(made.size)} in {count(made.folders.length, 'folder')}{made.limit
		? `, of at most ${bytes(made.limit)}`
		: ''}
</p>
{#if !made.limit}
	<p class="mt-1 text-sm text-soft">
		There is no limit. The server's operator can set one with SHELFPHONIC_OUTPUT_MAX_BYTES.
	</p>
{/if}
{#if removing.error}<div class="mt-3"><Notice>{removing.error}</Notice></div>{/if}
{#if removing.done}<div class="mt-3"><Notice tone="done">{removing.done}</Notice></div>{/if}

{#if made.folders.length > 0}
	<ul class="mt-4">
		{#each made.folders as folder (folder.folder)}
			<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
				<div class="min-w-0 grow">
					<p class="font-medium break-words">{folder.folder}</p>
					<p class="text-sm break-words text-soft">
						{folder.files.map((file) => file.name).join(', ') || 'No files'} · {bytes(folder.size)}
					</p>
				</div>
				<button
					class="button button-danger"
					aria-label="Delete {folder.folder}"
					disabled={removing.busy}
					onclick={() => ask(folder.folder)}
				>
					Delete
				</button>
			</li>
		{/each}
	</ul>
{/if}

<Confirm
	bind:this={confirm}
	title="Delete these files?"
	body="The files in {chosen} are deleted from the server. This can't be undone."
	action="Delete"
	onconfirm={remove}
/>
