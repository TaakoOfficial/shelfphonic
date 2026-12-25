<script lang="ts">
	import { ArrowDown, ArrowUp } from '@lucide/svelte';
	import { onMount, tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type WorkSummary } from '#lib/api/client.ts';
	import { names } from '#lib/format.ts';
	import { moved, sectionNames, type Section } from '#lib/home.ts';
	import { Task } from '#lib/task.svelte.ts';
	import Notice from './Notice.svelte';

	interface Props {
		sections: Section[];
		/** Called once the page has been arranged anew, or left as it was. */
		onclose: (changed: boolean) => void;
	}
	let { sections, onclose }: Props = $props();

	// A copy to arrange. The page changes only once it is saved.
	// svelte-ignore state_referenced_locally
	let draft = $state.raw(sections.map((s) => ({ ...s })));
	let said = $state('');
	const task = new Task();

	let dismissed = $state.raw<WorkSummary[]>([]);
	let turnedDown = $state<HTMLElement>();
	const restoring = new Task();
	onMount(() => {
		void restoring.run(async () => (dismissed = await ok(api.GET('/api/v1/home/dismissed'))));
	});

	/** Lets a book be suggested again, which the page shows at once. */
	async function restore(work: WorkSummary) {
		const done = await restoring.run(async () => {
			await ok(
				api.DELETE('/api/v1/home/dismissed/{work_id}', { params: { path: { work_id: work.id } } })
			);
			dismissed = dismissed.filter((d) => d.id !== work.id);
			await invalidateAll();
		}, `${work.title} can be suggested again.`);
		if (!done) return;
		// The button pressed is gone.
		await tick();
		turnedDown?.focus();
	}

	function move(index: number, by: -1 | 1) {
		const next = moved(draft, index, by);
		if (next === draft) return;
		draft = next;
		said = `${sectionNames[draft[index + by]!.id]} is now number ${index + by + 1} of ${draft.length}.`;
	}

	function show(index: number, shown: boolean) {
		draft = draft.map((s, i) => (i === index ? { ...s, hidden: !shown } : s));
	}

	async function save() {
		const done = await task.run(() =>
			ok(api.PUT('/api/v1/home/layout', { body: { sections: draft } }))
		);
		if (done) onclose(true);
	}

	async function reset() {
		if (await task.run(() => ok(api.DELETE('/api/v1/home/layout')))) onclose(true);
	}
</script>

<section class="panel mb-4 p-4 sm:p-5" aria-labelledby="arrange-heading">
	<h2 id="arrange-heading" class="font-semibold">Arrange your home page</h2>
	<p class="mt-1 text-sm text-soft">
		This is kept with your account. A section with nothing to show is left out.
	</p>
	<ol class="mt-3 max-w-lg">
		{#each draft as section, i (section.id)}
			<li class="flex items-center gap-2 border-t border-line py-1.5">
				<label class="flex min-h-11 min-w-0 flex-1 items-center gap-3">
					<input
						type="checkbox"
						class="size-4 shrink-0"
						checked={!section.hidden}
						onchange={(e) => show(i, e.currentTarget.checked)}
					/>
					<span class="sr-only">Show </span>
					<span class="min-w-0 break-words">{sectionNames[section.id]}</span>
				</label>
				<button
					class="button size-11 shrink-0 p-0 aria-disabled:opacity-40"
					aria-label="Move {sectionNames[section.id]} up"
					aria-disabled={i === 0}
					onclick={() => move(i, -1)}
				>
					<ArrowUp size={16} aria-hidden="true" />
				</button>
				<button
					class="button size-11 shrink-0 p-0 aria-disabled:opacity-40"
					aria-label="Move {sectionNames[section.id]} down"
					aria-disabled={i === draft.length - 1}
					onclick={() => move(i, 1)}
				>
					<ArrowDown size={16} aria-hidden="true" />
				</button>
			</li>
		{/each}
	</ol>
	<p class="sr-only" role="status">{said}</p>
	{#if dismissed.length > 0 || restoring.done}
		<h3 class="mt-4 text-sm font-semibold" tabindex="-1" bind:this={turnedDown}>
			Books not suggested to you
		</h3>
		<ul class="mt-1 max-w-lg" aria-label="Books not suggested to you">
			{#each dismissed as work (work.id)}
				<li class="flex items-center gap-3 border-t border-line py-1.5">
					<a class="min-w-0 flex-1 break-words hover:underline" href="/book/{work.id}">
						{work.title}
						{#if work.authors.length > 0}
							<span class="block text-sm text-soft">{names(work.authors)}</span>
						{/if}
					</a>
					<button
						class="button shrink-0"
						aria-label="Suggest again: {work.title}"
						disabled={restoring.busy}
						onclick={() => restore(work)}
					>
						Suggest again
					</button>
				</li>
			{/each}
		</ul>
	{/if}
	<p class="mt-1 text-sm text-soft" role="status">{restoring.done}</p>
	{#if restoring.error}<Notice>{restoring.error}</Notice>{/if}
	{#if task.error}<Notice>{task.error}</Notice>{/if}
	<div class="mt-4 flex flex-wrap gap-2">
		<button class="button button-main" disabled={task.busy} onclick={save}>Save</button>
		<button class="button" disabled={task.busy} onclick={() => onclose(false)}>Cancel</button>
		<button class="button" disabled={task.busy} onclick={reset}>Use the usual layout</button>
	</div>
</section>
