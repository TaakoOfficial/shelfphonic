<script lang="ts">
	import { untrack } from 'svelte';
	import { SvelteMap, SvelteSet } from 'svelte/reactivity';
	import { api, messageOf, ok, type MatchItemPage, type MatchRun } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { count } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';
	import Proposal from './Proposal.svelte';

	interface Props {
		run: MatchRun;
		/** What was asked. */
		source: string;
		enabled: boolean;
		/** Called after a decision, to bring the counts up to date. */
		onchange: () => Promise<void>;
	}
	let { run, source, enabled, onchange }: Props = $props();

	type Show = 'review' | 'applied' | 'rest';
	let show = $state<Show>('review');
	let number = $state(1);
	let shown = $state<MatchItemPage | null>(null);
	let failed = $state('');
	const selected = new SvelteSet<string>();
	/** What a person ticked, kept while the list is read again. */
	const choices = new SvelteMap<string, string[]>();
	const deciding = new Task();

	const tabs = $derived([
		{ id: 'review' as const, label: 'To review', number: run.counts.proposed },
		{ id: 'applied' as const, label: 'Updated', number: run.counts.applied },
		{
			id: 'rest' as const,
			label: 'Left as they were',
			number: run.counts.unmatched + run.counts.skipped + run.counts.failed
		}
	]);

	async function load() {
		const query = { show, page: number };
		try {
			const found = await ok(api.GET('/api/v1/matching/items', { params: { query } }));
			if (query.show !== show || query.page !== number) return;
			// The last book of a page was decided.
			if (found.items.length === 0 && number > 1) number -= 1;
			else shown = found;
			failed = '';
		} catch (error) {
			failed = messageOf(error);
		}
	}

	// Read again when the page or tab changes, and when the run has moved on.
	const moved = $derived(
		[run.created_at, run.counts.proposed, run.counts.applied, tabs[2]?.number].join()
	);
	$effect(() => {
		void [show, number, moved];
		untrack(() => void load());
	});

	const items = $derived(shown?.items ?? []);
	const pages = $derived(shown ? Math.ceil(shown.total / shown.page_size) : 0);
	const chosen = $derived(items.filter((item) => selected.has(item.work_id)));
	const certain = $derived(items.filter((item) => item.confident));

	function choose(tab: Show) {
		show = tab;
		number = 1;
		shown = null;
		selected.clear();
		deciding.done = '';
	}

	function turn(to: number) {
		number = to;
		selected.clear();
	}

	function decide(work: () => Promise<unknown>, done: string) {
		void deciding.run(async () => {
			try {
				await work();
			} finally {
				await onchange();
				await load();
			}
		}, done);
	}

	function accept() {
		const work_ids = chosen.map((item) => item.work_id);
		decide(
			async () => {
				await ok(api.POST('/api/v1/matching/accept', { body: { work_ids } }));
				selected.clear();
			},
			`Filled the empty details of ${count(work_ids.length, 'book')}.`
		);
	}
</script>

<section class="mt-8" aria-labelledby="results-heading">
	<h2 id="results-heading" class="sr-only">Results</h2>
	<div class="flex flex-wrap gap-2">
		{#each tabs as tab (tab.id)}
			<button
				class={['button', show === tab.id && 'button-main']}
				aria-pressed={show === tab.id}
				onclick={() => choose(tab.id)}
			>
				{tab.label} ({tab.number.toLocaleString()})
			</button>
		{/each}
	</div>

	{#if failed}<div class="mt-4"><Notice>{failed}</Notice></div>{/if}
	{#if deciding.error}<div class="mt-4"><Notice>{deciding.error}</Notice></div>{/if}
	{#if deciding.done}<div class="mt-4"><Notice tone="done">{deciding.done}</Notice></div>{/if}

	{#if show === 'review' && items.length > 0}
		<div class="mt-4 flex flex-wrap items-center gap-3">
			<button
				class="button button-main"
				onclick={accept}
				disabled={deciding.busy || !enabled || chosen.length === 0}
			>
				Accept selected ({chosen.length})
			</button>
			<button
				class="button"
				onclick={() => certain.forEach((item) => selected.add(item.work_id))}
				disabled={certain.length === 0}
			>
				Select certain matches
			</button>
			<p class="w-full text-sm text-soft">
				Accepting several fills only empty details. To replace something, open one book and choose.
			</p>
		</div>
	{/if}

	{#if shown}
		<ul class="mt-4" aria-label="Books">
			{#each items as item (item.work_id)}
				<Proposal
					{item}
					{enabled}
					{source}
					editionYear={run.source === 'dnb' || run.source === 'loc'}
					{selected}
					{choices}
					busy={deciding.busy}
					onaccept={(fields) =>
						decide(
							() =>
								ok(
									api.POST('/api/v1/matching/items/{work_id}/accept', {
										params: { path: { work_id: item.work_id } },
										body: { fields }
									})
								),
							`Updated “${item.title}”.`
						)}
					onskip={() =>
						decide(
							() =>
								ok(
									api.POST('/api/v1/matching/items/{work_id}/skip', {
										params: { path: { work_id: item.work_id } }
									})
								),
							`Left “${item.title}” as it was.`
						)}
				/>
			{:else}
				<li class="py-4 text-soft">
					{#if show === 'review'}
						{run.state === 'looking'
							? 'Nothing to review yet. Books appear here as they are found.'
							: 'Nothing is waiting for you.'}
					{:else if show === 'applied'}
						No book has been updated from this lookup.
					{:else}
						No book has been left as it was.
					{/if}
				</li>
			{/each}
		</ul>
	{:else if !failed}
		<p class="mt-4 text-soft" role="status">Loading…</p>
	{/if}

	{#if pages > 1}
		<nav aria-label="Pages of results" class="mt-6 flex items-center justify-center gap-4">
			<button class="button" onclick={() => turn(number - 1)} disabled={number <= 1}>
				Previous
			</button>
			<span>Page {number} of {pages}</span>
			<button class="button" onclick={() => turn(number + 1)} disabled={number >= pages}>
				Next
			</button>
		</nav>
	{/if}
</section>
