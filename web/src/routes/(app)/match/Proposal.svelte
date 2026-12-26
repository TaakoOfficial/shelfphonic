<script lang="ts">
	import type { SvelteMap, SvelteSet } from 'svelte/reactivity';
	import type { LookupField, MatchItem } from '#lib/api/client.ts';
	import Cover from '#lib/components/Cover.svelte';

	interface Props {
		item: MatchItem;
		enabled: boolean;
		/** What was asked. */
		source: string;
		/** Whether the source's year is that of an edition, not of first publication. */
		editionYear: boolean;
		busy: boolean;
		selected: SvelteSet<string>;
		choices: SvelteMap<string, string[]>;
		onaccept: (fields: LookupField[]) => void;
		onskip: () => void;
	}
	let { item, enabled, source, editionYear, busy, selected, choices, onaccept, onskip }: Props =
		$props();

	const LABELS: Record<LookupField, string> = {
		title: 'Title',
		subtitle: 'Subtitle',
		authors: 'Authors',
		published_year: 'First published',
		genres: 'Genres',
		description: 'Description',
		cover: 'Cover'
	};
	let open = $state(false);
	/** Only gaps are ticked until the person says otherwise. */
	const take = $derived(
		choices.get(item.work_id) ??
			item.changes
				.filter((c) => !c.current && !c.edited)
				.filter((c) => !editionYear || c.field !== 'published_year')
				.map((c) => c.field)
	);
	const taken = $derived(
		item.changes.filter((c) => !c.edited && take.includes(c.field)).map((c) => c.field)
	);
	function tick(field: LookupField, on: boolean) {
		choices.set(item.work_id, on ? [...take, field] : take.filter((f) => f !== field));
	}
	function select(on: boolean) {
		if (on) selected.add(item.work_id);
		else selected.delete(item.work_id);
	}
	const picture = $derived(
		item.match_cover_url ??
			(item.match_cover_id ? `/api/v1/metadata/covers/${item.match_cover_id}` : null)
	);
	const found = $derived(
		[item.match_title, item.match_authors.join('; '), item.match_year].filter(Boolean).join(', ')
	);
</script>

<li class="border-b border-line py-4">
	<div class="flex items-start gap-3">
		{#if item.state === 'proposed'}
			<input
				type="checkbox"
				class="mt-1 size-4 shrink-0"
				aria-label="Select {item.title}"
				checked={selected.has(item.work_id)}
				onchange={(e) => select(e.currentTarget.checked)}
			/>
		{/if}
		<div class="aspect-2/3 w-14 shrink-0 overflow-hidden rounded-md" aria-hidden="true">
			<Cover id={item.work_id} title={item.title} cover={item.cover} />
		</div>
		<div class="min-w-0 flex-1 break-words">
			<h3 class="font-serif font-semibold">
				<a class="hover:underline" href="/book/{item.work_id}">{item.title}</a>
			</h3>
			{#if item.authors.length > 0}<p class="text-sm text-soft">{item.authors.join('; ')}</p>{/if}
			{#if item.state === 'proposed'}
				<p class="mt-1 text-sm">
					<span class={['font-semibold', !item.confident && 'text-warn']}>
						{item.confident ? 'Certain match' : 'Check this is the same book'}:
					</span>
					{found}
				</p>
				{#if item.match_age_rating != null}
					<p class="mt-1 text-sm text-soft">
						It says age {item.match_age_rating} and up. An administrator decides about that in Settings,
						under Libraries.
					</p>
				{/if}
			{/if}
			{#if item.note}<p class="mt-1 text-sm text-soft">{item.note}</p>{/if}
			{#if item.state === 'skipped'}<p class="mt-1 text-sm text-soft">You skipped it.</p>{/if}
		</div>
	</div>

	{#if item.state === 'proposed'}
		<details class="mt-3" bind:open>
			<summary class="button w-fit cursor-pointer">
				<!-- The space is outside: Svelte drops it at the start of an element. -->
				Compare and choose <span class="sr-only">{item.title}</span>
			</summary>
			{#if open}
				<form
					onsubmit={(event) => {
						event.preventDefault();
						onaccept(taken);
					}}
				>
					<ul>
						{#each item.changes as change (change.field)}
							<li class="border-t border-line py-3">
								<label class="flex items-start gap-3">
									<input
										type="checkbox"
										class="mt-1 size-4 shrink-0"
										disabled={change.edited}
										checked={!change.edited && take.includes(change.field)}
										onchange={(e) => tick(change.field, e.currentTarget.checked)}
									/>
									<span class="min-w-0 flex-1 break-words">
										<span class="font-medium">
											{change.field === 'published_year' && editionYear
												? 'Year of edition'
												: LABELS[change.field]}
										</span>
										{#if change.edited}
											<span class="text-sm text-warn"> Edited by hand, so it is kept</span>
										{/if}
										<span class="mt-1 block text-sm text-soft">
											Now: <span class="line-clamp-4 inline">{change.current ?? 'nothing'}</span>
										</span>
										{#if change.found}
											<span class="mt-1 line-clamp-6 block whitespace-pre-line">
												{change.found}
											</span>
										{/if}
									</span>
								</label>
								{#if change.field === 'cover' && picture && enabled}
									<img
										src={picture}
										alt="Cover found by {source}"
										class="mt-3 ml-7 aspect-2/3 w-28 rounded-md bg-raised object-cover"
									/>
								{/if}
							</li>
						{/each}
					</ul>
					<div class="mt-2 flex flex-wrap gap-3">
						<button class="button button-main" disabled={busy || !enabled || taken.length === 0}>
							Use chosen details
						</button>
						<button type="button" class="button" onclick={onskip} disabled={busy}>Skip</button>
					</div>
				</form>
			{/if}
		</details>
		{#if !open}
			<button class="button mt-2" onclick={onskip} disabled={busy}>
				Skip <span class="sr-only">{item.title}</span>
			</button>
		{/if}
	{/if}
</li>
