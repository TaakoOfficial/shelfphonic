<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto, invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import SmartForm, { type Draft } from '#lib/components/SmartForm.svelte';
	import { count } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { summary } from '#lib/smart.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const smart = $derived(data.smart);
	const works = $derived(data.works);
	const pages = $derived(Math.ceil(works.total / works.page_size));
	const mayChange = $derived(!smart.shared || session.user?.can_edit);

	let editing = $state(false);
	const task = new Task();
	let confirm = $state<Confirm>();
	const path = () => ({ id: smart.id });

	async function save({ name, description, rules }: Draft) {
		const body = { name, description, rules };
		await ok(api.PATCH('/api/v1/smart-collections/{id}', { params: { path: path() }, body }));
		await invalidateAll();
		editing = false;
	}
	const destroy = () =>
		task.run(async () => {
			await ok(api.DELETE('/api/v1/smart-collections/{id}', { params: { path: path() } }));
			await goto('/lists');
		});
</script>

<svelte:head><title>{smart.name} – {instance.name}</title></svelte:head>

<h1 class="title-page break-words">{smart.name}</h1>
<p class="mt-1 text-soft" role="status">
	{smart.shared ? 'Smart collection' : 'Your smart collection'}, {count(works.total, 'book')}
</p>
{#if smart.description}
	<p class="mt-3 max-w-[68ch] font-serif leading-relaxed whitespace-pre-line">
		{smart.description}
	</p>
{/if}

{#if editing}
	<div class="mt-5">
		<SmartForm
			libraries={data.libraries}
			saved={{ ...smart, description: smart.description ?? '' }}
			onsave={save}
			oncancel={() => (editing = false)}
		/>
	</div>
{:else}
	<p class="mt-3 max-w-[68ch] break-words">{summary(smart.rules)}</p>
	{#if mayChange}
		<div class="mt-4 flex flex-wrap gap-3">
			<button class="button" onclick={() => (editing = true)}>Edit rules</button>
			<button class="button button-danger" onclick={() => confirm?.open()}>Delete</button>
		</div>
	{/if}
	{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}

	<div class="mt-8">
		{#if works.items.length > 0}
			<Shelf works={works.items} label="Books" />
		{:else}
			<p class="max-w-lg text-soft">
				No book matches right now. Books appear here as soon as they do.
			</p>
		{/if}
	</div>
	{#if pages > 1}
		<nav aria-label="Pages" class="mt-10 flex items-center justify-center gap-4">
			{#if works.page > 1}
				<a class="button" rel="prev" href="/lists/smart/{smart.id}?page={works.page - 1}">
					Previous
				</a>
			{/if}
			<span>Page {works.page} of {pages.toLocaleString()}</span>
			{#if works.page < pages}
				<a class="button" rel="next" href="/lists/smart/{smart.id}?page={works.page + 1}">Next</a>
			{/if}
		</nav>
	{/if}
{/if}

<Confirm
	bind:this={confirm}
	title="Delete {smart.name}?"
	body="Only the rules are deleted. The books stay in your library."
	action="Delete"
	onconfirm={destroy}
/>
