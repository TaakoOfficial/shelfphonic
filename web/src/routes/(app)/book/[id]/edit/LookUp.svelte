<script lang="ts">
	import { untrack } from 'svelte';
	import {
		api,
		ok,
		type Match,
		type MetadataSource,
		type PluginMatch,
		type SourceSetting,
		type WorkDetail
	} from '#lib/api/client.ts';
	import Cover from '#lib/components/Cover.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		work: WorkDetail;
		/** The built-in sources that are turned on. */
		builtIn: SourceSetting[];
		/** Plugins that may be asked. */
		plugins: MetadataSource[];
		/** Called after something was applied to the book. */
		onapplied: () => Promise<void>;
		/** Called after a search of a built-in source. */
		onsearched: () => void;
	}
	let { work, builtIn, plugins, onapplied, onsearched }: Props = $props();

	/** A built-in source has a `builtIn` name; the others are plugins. */
	type Choice = { key: string; id: string; name: string; builtIn?: SourceSetting['id'] };
	const sources = $derived<Choice[]>([
		...builtIn.map((s) => ({ key: s.id, id: s.id, name: s.name, builtIn: s.id })),
		...plugins.map((p) => ({ key: `plugin ${p.id}`, id: p.id, name: p.name }))
	]);
	let picked = $state<string>();
	const source = $derived(sources.find((s) => s.key === picked) ?? sources[0]);
	/** Where the matches shown came from. */
	let from = $state<Choice>({ key: '', id: '', name: '' });
	/** A match from either kind of source, with what its cover is asked for by. */
	type Found = Omit<Match, 'cover_id' | 'source'> & {
		cover_id?: number | string | null;
		description?: string | null;
	};

	let title = $state(untrack(() => work.title));
	let author = $state(untrack(() => work.authors[0]?.name ?? ''));
	let matches = $state<Found[] | null>(null);
	let chosen = $state<{ match: Found; description: string | null } | null>(null);
	/** The fields to take from the chosen match. */
	let take = $state<string[]>([]);
	const searching = new Task();
	const applying = new Task();

	function search(event: SubmitEvent) {
		event.preventDefault();
		applying.done = '';
		const asked = source;
		if (!asked) return;
		void searching.run(async () => {
			chosen = null;
			matches = null;
			from = asked;
			const path = { id: work.id };
			const query = { title, author: author || null };
			if (asked.builtIn) {
				const params = { path, query: { ...query, source: asked.builtIn } };
				matches = await ok(api.GET('/api/v1/works/{id}/matches', { params }));
				onsearched();
				return;
			}
			const params = { path, query: { ...query, plugin: asked.id } };
			const found: PluginMatch[] = await ok(
				api.GET('/api/v1/works/{id}/plugin-matches', { params })
			);
			matches = found.map((m) => ({
				...m,
				authors: m.authors ?? [],
				genres: m.genres ?? [],
				cover_id: m.has_cover ? m.id : null
			}));
		});
	}

	const joined = (people: string[]) => people.join('; ');
	const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

	/** What the chosen match would change. */
	const rows = $derived.by(() => {
		if (!chosen) return [];
		const { match, description } = chosen;
		return [
			{ key: 'title', label: 'Title', now: work.title, found: match.title },
			{ key: 'subtitle', label: 'Subtitle', now: work.subtitle, found: match.subtitle },
			{
				key: 'authors',
				label: 'Authors',
				now: joined(work.authors.map((a) => a.name)),
				found: joined(match.authors)
			},
			{
				key: 'published_year',
				// A library catalogue knows editions, not when the work first came out.
				label:
					from.builtIn && from.builtIn !== 'openlibrary' ? 'Year of edition' : 'First published',
				now: work.published_year?.toString(),
				found: match.published_year?.toString()
			},
			{
				key: 'genres',
				label: 'Genres',
				now: joined(work.genres.map((g) => g.name)),
				found: joined(match.genres)
			},
			{ key: 'description', label: 'Description', now: work.description, found: description }
		]
			.map((row) => ({ ...row, now: row.now ?? '', found: row.found ?? '' }))
			.filter((row) => row.found && !same(row.now, row.found));
	});

	const locked = (key: string) => work.locked_fields.includes(key);

	const compare = (match: Found) =>
		searching.run(async () => {
			let description = match.description ?? null;
			if (from.builtIn === 'openlibrary') {
				const params = { path: { id: work.id, match_id: match.id } };
				const detail = await ok(api.GET('/api/v1/works/{id}/matches/{match_id}', { params }));
				description = detail.description ?? null;
			}
			chosen = { match, description };
			// Only gaps are filled unless the person says otherwise.
			take = rows
				.filter((row) => !row.now && !locked(row.key))
				.filter((row) => row.label !== 'Year of edition')
				.map((row) => row.key);
			if (match.cover_id && !work.cover && !locked('cover')) take.push('cover');
		});

	function apply(event: SubmitEvent) {
		event.preventDefault();
		if (!chosen) return;
		const { match, description } = chosen;
		const body = {
			...(take.includes('title') && { title: match.title }),
			...(take.includes('subtitle') && { subtitle: match.subtitle }),
			...(take.includes('authors') && { authors: match.authors }),
			...(take.includes('published_year') && { published_year: match.published_year }),
			...(take.includes('genres') && { genres: match.genres }),
			...(take.includes('description') && { description })
		};
		const coverId = take.includes('cover') ? match.cover_id : null;
		void applying.run(async () => {
			const path = { id: work.id };
			try {
				if (Object.keys(body).length > 0) {
					await ok(api.PATCH('/api/v1/works/{id}', { params: { path }, body }));
				}
				if (typeof coverId === 'number') {
					const choice = { cover_id: coverId };
					await ok(api.PUT('/api/v1/works/{id}/cover', { params: { path }, body: choice }));
				} else if (coverId) {
					const choice = { plugin: from.id, match_id: coverId };
					await ok(api.PUT('/api/v1/works/{id}/plugin-cover', { params: { path }, body: choice }));
				}
			} finally {
				// The text may have been saved even if the cover could not be.
				await onapplied();
			}
			chosen = null;
			matches = null;
		}, 'Details updated. Scans will leave them alone.');
	}
</script>

<section class="mt-12 border-t border-line pt-6">
	<h2 class="title-section">Look up details</h2>
	{#if sources.length === 0}
		<p class="mt-2 text-soft">
			Looking up details online is off.
			{#if session.user?.role === 'admin'}
				You can turn it on in <a class="link underline" href="/settings/libraries">Libraries</a>.
			{:else}
				An administrator can turn it on.
			{/if}
		</p>
	{:else}
		<p class="mt-2 text-soft">
			Searching sends the title and author below to {source?.builtIn
				? `${source.name}, an outside service`
				: `the ${source?.name} plugin`}.
		</p>
		<form class="mt-4 flex flex-wrap items-end gap-3" onsubmit={search}>
			{#if sources.length > 1}
				<label class="flex flex-col gap-1.5 font-medium">
					Look in
					<select class="field" bind:value={() => source?.key ?? '', (v) => (picked = v)}>
						{#each sources as option (option.key)}
							<option value={option.key}>{option.name}</option>
						{/each}
					</select>
				</label>
			{/if}
			<div class="min-w-48 flex-1">
				<Field label="Search title" bind:value={title} maxlength={300} required />
			</div>
			<div class="min-w-48 flex-1">
				<Field label="Search author" bind:value={author} maxlength={200} />
			</div>
			<button class="button" disabled={searching.busy}>Search {source?.name}</button>
		</form>
		{#if searching.busy}
			<p class="mt-3 text-soft" role="status">Asking {from.name}…</p>
		{/if}
		{#if searching.error}<div class="mt-4"><Notice>{searching.error}</Notice></div>{/if}
		{#if applying.error}<div class="mt-4"><Notice>{applying.error}</Notice></div>{/if}
		{#if applying.done}<div class="mt-4"><Notice tone="done">{applying.done}</Notice></div>{/if}

		{#if matches && !chosen}
			<ul class="mt-4" aria-label="Matches">
				{#each matches as match (match.id)}
					<li class="flex items-center justify-between gap-4 border-b border-line py-2">
						<span class="min-w-0 break-words">
							<span class="font-serif font-semibold">{match.title}</span>
							<span class="block text-sm text-soft">
								{[joined(match.authors), match.published_year].filter(Boolean).join(', ')}
							</span>
							{#if match.age_rating != null}
								<span class="block text-sm">
									Says age {match.age_rating} and up: “{match.age_statement}”
								</span>
							{/if}
						</span>
						<button
							class="button shrink-0"
							onclick={() => compare(match)}
							disabled={searching.busy}
						>
							Compare
						</button>
					</li>
				{:else}
					<li class="py-2 text-soft">
						Nothing matches. Try a shorter title, or leave out the author.
					</li>
				{/each}
			</ul>
		{/if}

		{#if chosen}
			<form class="mt-5" onsubmit={apply}>
				<h3 class="font-semibold">
					{rows.length || chosen.match.cover_id
						? 'Choose what to take'
						: 'This book already has these details.'}
				</h3>
				<ul class="mt-2">
					{#each rows as row (row.key)}
						<li class="border-b border-line py-3">
							<label class="flex items-start gap-3">
								<input type="checkbox" class="mt-1 size-4" value={row.key} bind:group={take} />
								<span class="min-w-0 flex-1 break-words">
									<span class="font-medium">{row.label}</span>
									{#if locked(row.key)}<span class="text-sm text-warn"> Edited by hand</span>{/if}
									<span class="mt-1 block text-sm text-soft">
										Now: <span class="line-clamp-4 inline">{row.now || 'nothing'}</span>
									</span>
									<span class="mt-1 line-clamp-6 block whitespace-pre-line">{row.found}</span>
								</span>
							</label>
						</li>
					{/each}
					{#if chosen.match.cover_id}
						<li class="border-b border-line py-3">
							<label class="flex items-start gap-3">
								<input type="checkbox" class="mt-1 size-4" value="cover" bind:group={take} />
								<span>
									<span class="font-medium">Cover</span>
									{#if locked('cover')}<span class="text-sm text-warn"> Edited by hand</span>{/if}
								</span>
							</label>
							<div class="mt-3 ml-7 flex gap-4">
								<figure class="w-28">
									<div class="aspect-2/3 overflow-hidden rounded-md">
										{#key work.cover?.version}
											<Cover id={work.id} title={work.title} cover={work.cover} />
										{/key}
									</div>
									<figcaption class="mt-1 text-sm text-soft">Now</figcaption>
								</figure>
								<figure class="w-28">
									<img
										src={!from.builtIn
											? `/api/v1/metadata/plugins/${from.id}/cover?match_id=${encodeURIComponent(chosen.match.id)}`
											: `/api/v1/metadata/covers/${chosen.match.cover_id}`}
										alt="Cover found on {from.name}"
										class="aspect-2/3 w-full rounded-md bg-raised object-cover"
									/>
									<figcaption class="mt-1 text-sm text-soft">{from.name}</figcaption>
								</figure>
							</div>
						</li>
					{/if}
				</ul>
				{#if chosen.match.age_rating != null}
					<p class="mt-3 text-sm text-soft">
						{from.name} says age {chosen.match.age_rating} and up. This is not applied here; an administrator
						decides under “Suggested age ratings”, if this is the same title and author as the book.
					</p>
				{/if}
				<div class="mt-4 flex gap-3">
					<button class="button button-main" disabled={applying.busy || take.length === 0}>
						Use chosen details
					</button>
					<button type="button" class="button" onclick={() => (chosen = null)}>Back</button>
				</div>
			</form>
		{/if}
	{/if}
</section>
