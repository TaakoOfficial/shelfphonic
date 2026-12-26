<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto, invalidateAll } from '$app/navigation';
	import { untrack } from 'svelte';
	import { api, ok, type WorkDetail, type WorkSummary } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { ageLabel, AGES, names, splitNames } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import RatingSuggestions from '#lib/components/RatingSuggestions.svelte';
	import LookUp from './LookUp.svelte';

	let { data } = $props();
	const work = $derived(data.work);
	const joined = (people: { name: string }[]) => people.map((p) => p.name).join('; ');

	const formOf = (w: WorkDetail) => ({
		title: w.title,
		subtitle: w.subtitle ?? '',
		authors: joined(w.authors),
		series: w.series.map((s) => ({ name: s.name, sequence: s.sequence ?? '' })),
		year: w.published_year?.toString() ?? '',
		genres: joined(w.genres),
		age: w.age_rating?.toString() ?? '',
		description: w.description ?? ''
	});
	let form = $state(untrack(() => formOf(data.work)));

	const saving = new Task();
	async function save(event: SubmitEvent) {
		event.preventDefault();
		const before = formOf(work);
		// Only what changed is sent, because every field sent is locked against scans.
		const changed = <K extends keyof typeof form>(key: K) =>
			JSON.stringify(form[key]) !== JSON.stringify(before[key]);
		const saved = await saving.run(() =>
			ok(
				api.PATCH('/api/v1/works/{id}', {
					params: { path: { id: work.id } },
					body: {
						...(changed('title') && { title: form.title }),
						...(changed('subtitle') && { subtitle: form.subtitle || null }),
						...(changed('authors') && { authors: splitNames(form.authors) }),
						...(changed('series') && {
							series: form.series
								.filter((s) => s.name.trim())
								.map((s) => ({ name: s.name, sequence: s.sequence || null }))
						}),
						...(changed('year') && { published_year: form.year ? Number(form.year) : null }),
						...(changed('genres') && { genres: splitNames(form.genres) }),
						...(changed('age') && { age_rating: form.age ? Number(form.age) : null }),
						...(changed('description') && { description: form.description || null })
					}
				})
			)
		);
		if (saved) await goto(`/book/${work.id}`);
	}

	/** Brings in what was applied from a lookup, keeping anything typed and not yet saved. */
	async function refresh() {
		const before = formOf(work);
		await invalidateAll();
		const after = formOf(data.work);
		const changed = Object.entries(after).filter(
			([key, value]) => JSON.stringify(value) !== JSON.stringify(before[key as keyof typeof form])
		);
		Object.assign(form, Object.fromEntries(changed));
	}

	const FIELD_NAMES: Record<string, string> = {
		cover: 'cover',
		title: 'title',
		subtitle: 'subtitle',
		authors: 'authors',
		series: 'series',
		published_year: 'year',
		genres: 'genres',
		age_rating: 'age rating',
		description: 'description'
	};
	/** Whoever is held to an age rating may not decide one. */
	const mayRate = $derived(!session.user?.age_limited);
	/** A search may bring a suggested age with it. */
	let searches = $state(0);
	const locked = $derived(work.locked_fields.filter((f) => mayRate || f !== 'age_rating'));
	const unlocking = new Task();
	const unlock = () =>
		unlocking.run(async () => {
			const body = { unlock: locked };
			await ok(api.PATCH('/api/v1/works/{id}', { params: { path: { id: work.id } }, body }));
			await invalidateAll();
		}, 'The next full scan can update these again.');

	let query = $state('');
	let found = $state<WorkSummary[] | null>(null);
	const combining = new Task();
	function find(event: SubmitEvent) {
		event.preventDefault();
		void combining.run(async () => {
			const params = { query: { q: query, library: work.library_id, page_size: 10 } };
			const page = await ok(api.GET('/api/v1/works', { params }));
			found = page.items.filter((item) => item.id !== work.id);
		});
	}
	const combine = (other: WorkSummary) =>
		combining.run(async () => {
			const body = { work_ids: [other.id] };
			await ok(api.POST('/api/v1/works/{id}/merge', { params: { path: { id: work.id } }, body }));
			found = null;
			query = '';
			await invalidateAll();
		}, `“${other.title}” is now part of this book.`);
	const separate = (id: string) =>
		combining.run(async () => {
			await ok(api.POST('/api/v1/editions/{id}/split', { params: { path: { id } } }));
			await invalidateAll();
		}, 'That edition is now a book of its own.');
</script>

<svelte:head><title>Edit {work.title} – {instance.name}</title></svelte:head>

<div class="max-w-2xl">
	<h1 class="title-page">Edit details</h1>
	<p class="mt-2 text-soft">
		Changes are kept in Shelfphonic. Your files stay as they are, and scans won't undo what you
		edit.
	</p>

	<form class="mt-8 flex flex-col gap-5" onsubmit={save}>
		<Field label="Title" bind:value={form.title} required />
		<Field label="Subtitle" bind:value={form.subtitle} />
		<Field label="Authors" hint="Separate people with a semicolon." bind:value={form.authors} />
		<fieldset class="flex flex-col gap-3">
			<legend class="mb-1.5 font-medium">Series</legend>
			{#each form.series as entry, i (i)}
				<div class="flex gap-3">
					<input
						class="field"
						aria-label="Series name"
						placeholder="Name"
						bind:value={entry.name}
					/>
					<input
						class="field max-w-24"
						aria-label="Number in {entry.name || 'series'}"
						placeholder="No."
						bind:value={entry.sequence}
					/>
					<button type="button" class="button" onclick={() => form.series.splice(i, 1)}>
						Remove
					</button>
				</div>
			{/each}
			<button
				type="button"
				class="button self-start"
				onclick={() => form.series.push({ name: '', sequence: '' })}
			>
				Add to a series
			</button>
		</fieldset>
		<Field
			label="First published"
			inputmode="numeric"
			pattern="-?[0-9]{'{1,4}'}"
			bind:value={form.year}
		/>
		<Field label="Genres" hint="Separate genres with a semicolon." bind:value={form.genres} />
		{#if mayRate}
			<div class="flex flex-col gap-1.5">
				<label for="age-rating" class="font-medium">Age rating</label>
				<select
					id="age-rating"
					class="field"
					aria-describedby="age-rating-hint"
					bind:value={form.age}
				>
					<option value="">Not rated</option>
					{#each AGES as age (age)}
						<option value={String(age)}>{ageLabel(age)}</option>
					{/each}
				</select>
				<p id="age-rating-hint" class="text-sm text-soft">
					Accounts held to an age rating see this book only if it fits.
				</p>
			</div>
		{/if}
		<div class="flex flex-col gap-1.5">
			<label for="description" class="font-medium">Description</label>
			<textarea
				id="description"
				class="field font-serif leading-relaxed"
				rows="9"
				bind:value={form.description}></textarea>
		</div>
		{#if saving.error}<Notice>{saving.error}</Notice>{/if}
		<div class="flex gap-3">
			<button class="button button-main" disabled={saving.busy}>Save changes</button>
			<a class="button" href="/book/{work.id}">Cancel</a>
		</div>
	</form>

	<LookUp
		{work}
		builtIn={data.lookup.sources.filter((s) => s.enabled)}
		plugins={data.sources}
		onapplied={refresh}
		onsearched={() => (searches += 1)}
	/>

	{#if session.user?.role === 'admin'}
		<RatingSuggestions workId={work.id} seen={searches} onaccepted={refresh} />
	{/if}

	{#if locked.length > 0}
		<section class="mt-12 border-t border-line pt-6">
			<h2 class="title-section">Edited by hand</h2>
			<p class="mt-2 text-soft">
				Scans leave these alone: {locked.map((f) => FIELD_NAMES[f] ?? f).join(', ')}.
			</p>
			<button class="button mt-4" onclick={unlock} disabled={unlocking.busy}>
				Let scans update them
			</button>
		</section>
	{/if}
	{#if unlocking.error}<div class="mt-4"><Notice>{unlocking.error}</Notice></div>{/if}
	{#if unlocking.done}<div class="mt-4"><Notice tone="done">{unlocking.done}</Notice></div>{/if}

	<section class="mt-12 border-t border-line pt-6">
		<h2 class="title-section">Editions</h2>
		<p class="mt-2 text-soft">
			Bring together an audiobook and ebook of the same title, or separate books that were grouped
			by mistake.
		</p>
		<ul class="mt-4">
			{#each work.editions as edition (edition.id)}
				<li class="flex items-center justify-between gap-4 border-b border-line py-2">
					<span class="min-w-0 break-words">
						{edition.files[0]?.name}
						{#if edition.files.length > 1}and {edition.files.length - 1} more{/if}
					</span>
					{#if work.editions.length > 1}
						<button
							class="button shrink-0"
							onclick={() => separate(edition.id)}
							disabled={combining.busy}
						>
							Separate
						</button>
					{/if}
				</li>
			{/each}
		</ul>
		<form class="mt-5 flex items-end gap-3" onsubmit={find}>
			<div class="grow">
				<Field label="Combine with another book" type="search" bind:value={query} required />
			</div>
			<button class="button" disabled={combining.busy}>Find</button>
		</form>
		{#if combining.error}<div class="mt-4"><Notice>{combining.error}</Notice></div>{/if}
		{#if combining.done}<div class="mt-4"><Notice tone="done">{combining.done}</Notice></div>{/if}
		{#if found}
			<ul class="mt-3">
				{#each found as other (other.id)}
					<li class="flex items-center justify-between gap-4 border-b border-line py-2">
						<span>
							<span class="font-serif font-semibold">{other.title}</span>
							<span class="block text-sm text-soft">{names(other.authors)}</span>
						</span>
						<button
							class="button shrink-0"
							onclick={() => combine(other)}
							disabled={combining.busy}
						>
							Combine
						</button>
					</li>
				{:else}
					<li class="py-2 text-soft">No other book in this library matches.</li>
				{/each}
			</ul>
		{/if}
	</section>
</div>
