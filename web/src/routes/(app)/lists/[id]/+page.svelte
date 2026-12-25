<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick } from 'svelte';
	import { ArrowDown, ArrowUp, Play, X } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { api, ok, type ListDetail } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Cover from '#lib/components/Cover.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { count, names } from '#lib/format.ts';
	import { player, queueOf } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	// Takes each answer from the server, until the page is loaded again.
	let list = $derived(data.list);
	const mayChange = $derived(list.kind === 'playlist' || session.user?.can_edit);
	const queue = $derived(queueOf(list));
	const unfinished = $derived(
		queue.find(
			(q) => !list.entries.find((e) => e.edition_id === q.edition)?.work.progress?.finished
		)
	);

	const task = new Task();
	let name = $state('');
	let description = $state('');
	let editing = $state(false);
	let moved = $state('');
	let heading = $state<HTMLHeadingElement>();
	let confirm = $state<Confirm>();

	const path = () => ({ id: list.id });
	const change = async (body: { name?: string; description?: string; edition_ids?: string[] }) => {
		list = await ok(api.PATCH('/api/v1/lists/{id}', { params: { path: path() }, body }));
	};

	function play(edition: string) {
		const entry = queue.find((q) => q.edition === edition);
		if (entry) void player.open(entry.work, entry.edition, undefined, queue);
	}

	function startEditing() {
		name = list.name;
		description = list.description ?? '';
		editing = true;
	}
	async function save(event: SubmitEvent) {
		event.preventDefault();
		if (await task.run(() => change({ name, description }))) editing = false;
	}

	async function move(index: number, by: 1 | -1) {
		const ids = [...list.edition_ids];
		const [id] = ids.splice(index, 1);
		if (id === undefined) return;
		ids.splice(index + by, 0, id);
		const title = list.entries.find((e) => e.edition_id === id)?.work.title;
		if (!(await task.run(() => change({ edition_ids: ids })))) return;
		moved = `${title} is now number ${index + by + 1}.`;
		// Keeps the keyboard on the book that moved.
		await tick();
		const button = (which: string) => document.getElementById(`${which}-${id}`);
		const same = button(by < 0 ? 'up' : 'down') as HTMLButtonElement | null;
		(same?.disabled ? button(by < 0 ? 'down' : 'up') : same)?.focus();
	}

	async function remove(entry: ListDetail['entries'][number]) {
		const params = { path: { ...path(), edition: entry.edition_id } };
		const done = await task.run(async () => {
			list = await ok(api.DELETE('/api/v1/lists/{id}/items/{edition}', { params }));
		});
		if (!done) return;
		moved = `${entry.work.title} was taken off.`;
		await tick();
		heading?.focus();
	}

	const destroy = () =>
		task.run(async () => {
			await ok(api.DELETE('/api/v1/lists/{id}', { params: { path: path() } }));
			await goto('/lists');
		});
</script>

<svelte:head><title>{list.name} – {instance.name}</title></svelte:head>

<div class="max-w-3xl">
	<h1 class="title-page break-words outline-none" tabindex="-1" bind:this={heading}>{list.name}</h1>
	<p class="mt-1 text-soft">
		{list.kind === 'playlist' ? 'Your playlist' : 'Collection'}, {count(
			list.entries.length,
			'book'
		)}
	</p>
	{#if list.description}
		<p class="mt-3 max-w-[68ch] font-serif leading-relaxed whitespace-pre-line">
			{list.description}
		</p>
	{/if}

	<div class="mt-4 flex flex-wrap gap-3">
		{#if queue.length > 0}
			<button
				class="button button-main"
				onclick={() => play((unfinished ?? queue[0])?.edition ?? '')}
			>
				<Play size={16} fill="currentColor" aria-hidden="true" />Play
			</button>
		{/if}
		{#if mayChange && !editing}
			<button class="button" onclick={startEditing}>Rename</button>
			<button class="button button-danger" onclick={() => confirm?.open()}>Delete</button>
		{/if}
	</div>

	{#if editing}
		<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={save}>
			<Field label="Name" bind:value={name} required maxlength={200} />
			<div class="flex flex-col gap-1.5">
				<label for="description" class="font-medium">Description</label>
				<textarea id="description" class="field" rows="3" maxlength="2000" bind:value={description}
				></textarea>
			</div>
			<div class="flex gap-3">
				<button class="button button-main" disabled={task.busy}>Save</button>
				<button type="button" class="button" onclick={() => (editing = false)}>Cancel</button>
			</div>
		</form>
	{/if}

	{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
	<p class="sr-only" role="status">{moved}</p>

	{#if list.entries.length === 0}
		<p class="mt-8 text-soft">
			Nothing here. Open a book and choose “Add to a list” to put it on this one.
		</p>
	{:else}
		<ol class="mt-6 border-t border-line" aria-label="Books">
			{#each list.entries as entry, i (entry.edition_id)}
				{const work = $derived(entry.work)}
				{const playable = $derived(queue.some((q) => q.edition === entry.edition_id))}
				<li class="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-line py-3">
					<a href="/book/{work.id}" class="group flex min-w-48 flex-1 items-center gap-3">
						<span class="h-16 w-12 shrink-0 overflow-hidden rounded-[3px] text-[0.4rem]">
							<Cover
								id={work.id}
								title={work.title}
								author={names(work.authors)}
								cover={work.cover}
							/>
						</span>
						<span class="min-w-0">
							<span class="font-medium break-words group-hover:underline">{work.title}</span>
							<span class="block text-sm break-words text-soft">{names(work.authors)}</span>
							{#if !work.available}
								<span class="block text-sm text-warn">Files missing</span>
							{:else if work.progress?.finished}
								<span class="block text-sm text-soft">Finished</span>
							{/if}
						</span>
					</a>
					<div class="ml-auto flex">
						{#if playable}
							<button
								class="control"
								onclick={() => play(entry.edition_id)}
								aria-label="Play {work.title}"
							>
								<Play size={18} />
							</button>
						{/if}
						{#if mayChange}
							<button
								id="up-{entry.edition_id}"
								class="control"
								onclick={() => move(i, -1)}
								disabled={i === 0 || task.busy}
								aria-label="Move {work.title} up"
							>
								<ArrowUp size={18} />
							</button>
							<button
								id="down-{entry.edition_id}"
								class="control"
								onclick={() => move(i, 1)}
								disabled={i === list.entries.length - 1 || task.busy}
								aria-label="Move {work.title} down"
							>
								<ArrowDown size={18} />
							</button>
							<button
								class="control"
								onclick={() => remove(entry)}
								disabled={task.busy}
								aria-label="Take {work.title} off the list"
							>
								<X size={18} />
							</button>
						{/if}
					</div>
				</li>
			{/each}
		</ol>
	{/if}
</div>

<Confirm
	bind:this={confirm}
	title="Delete {list.name}?"
	body="The books stay in your library."
	action="Delete"
	onconfirm={destroy}
/>

<style>
	.control {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		place-items: center;
		border-radius: 0.5rem;
		color: var(--soft);
	}
	.control:hover:not(:disabled) {
		background: var(--raised);
		color: var(--ink);
	}
	.control:disabled {
		opacity: 0.35;
	}
</style>
