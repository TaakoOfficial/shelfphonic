<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import {
		Play,
		BookOpen,
		ChartPie,
		Headphones,
		LibraryBig,
		ListMusic,
		Podcast,
		SlidersHorizontal,
		Sparkles,
		Users
	} from '@lucide/svelte';
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type WorkSummary } from '#lib/api/client.ts';
	import Cover from '#lib/components/Cover.svelte';
	import HomeLayout from '#lib/components/HomeLayout.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import Panel from '#lib/components/Panel.svelte';
	import QueueLink from '#lib/components/QueueLink.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import { count, duration, fraction, names } from '#lib/format.ts';
	import { because, sectionNames } from '#lib/home.ts';
	import { player } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const total = $derived(data.all.total);
	// An episode takes the first place when it was heard after the newest book.
	const episode = $derived(
		data.episodes[0] &&
			(data.episodes[0].episode.progress?.updated_at ?? 0) >
				(data.started[0]?.progress?.updated_at ?? 0)
			? data.episodes[0]
			: undefined
	);
	const current = $derived(episode ? undefined : data.started[0]);
	const latest = $derived(episode ? undefined : (current ?? data.all.items[0]));
	const otherBooks = $derived(episode ? data.started : data.started.slice(1));
	const otherEpisodes = $derived(episode ? data.episodes.slice(1) : data.episodes);
	const reading = $derived(current?.progress?.fraction != null);
	const hour = new Date().getHours();
	const greeting =
		hour < 5 || hour >= 18 ? 'Good evening' : hour < 12 ? 'Good morning' : 'Good afternoon';
	const holdings = $derived([
		{
			label: 'Audiobooks',
			total: data.audiobooks,
			href: '/library?kind=audiobook',
			icon: Headphones
		},
		{ label: 'Ebooks', total: data.ebooks, href: '/library?kind=ebook', icon: BookOpen }
	]);
	const isAdmin = $derived(session.user?.role === 'admin');

	let arranging = $state(false);
	let arrangeButton = $state<HTMLButtonElement>();
	async function arranged(changed: boolean) {
		if (changed) await invalidateAll();
		arranging = false;
		await tick();
		arrangeButton?.focus();
	}

	/** The book just turned down, so that it can be undone on the spot. */
	let turnedDown = $state.raw<WorkSummary>();
	let undoButton = $state<HTMLButtonElement>();
	const turning = new Task();
	const address = (work: WorkSummary) => ({ params: { path: { work_id: work.id } } });

	async function dismiss(work: WorkSummary) {
		const done = await turning.run(async () => {
			await ok(api.PUT('/api/v1/home/dismissed/{work_id}', address(work)));
			await invalidateAll();
		});
		if (!done) return;
		turnedDown = work;
		// The button pressed went with the book.
		await tick();
		undoButton?.focus();
	}

	async function undo(work: WorkSummary) {
		const done = await turning.run(async () => {
			await ok(api.DELETE('/api/v1/home/dismissed/{work_id}', address(work)));
			await invalidateAll();
		});
		if (done) turnedDown = undefined;
	}

	const reasons = $derived(
		Object.fromEntries(data.recommended.map((r) => [r.work.id, because(r.reason)]))
	);
	const seriesNotes = $derived(
		Object.fromEntries(
			data.nextInSeries.map((n) => [
				n.work.id,
				`Book ${n.series.sequence} of ${n.series.name}, after ${n.after}`
			])
		)
	);
	const people = $derived(
		[
			{ title: 'Authors', param: 'author', list: data.favourites.authors },
			{ title: 'Narrators', param: 'narrator', list: data.favourites.narrators }
		].filter((group) => group.list.length > 0)
	);

	// A section with nothing in it is not drawn at all.
	const filled = $derived({
		continue: Boolean(episode || latest),
		collection: total > 0,
		also_started: otherBooks.length > 0 || otherEpisodes.length > 0,
		next_in_series: data.nextInSeries.length > 0,
		recommended: data.recommended.length > 0,
		new_episodes: data.newEpisodes.length > 0,
		recently_added: total > 0,
		favourites: people.length > 0,
		lists: data.playlists.length > 0 || data.smart.length > 0,
		shelves: data.rows.some((row) => row.page && row.page.total > 0)
	});
	const sections = $derived(data.sections.filter((s) => !s.hidden && filled[s.id]));
	const nothingYet = $derived(
		total === 0 && data.episodes.length === 0 && data.newEpisodes.length === 0
	);
</script>

<svelte:head><title>Home – {instance.name}</title></svelte:head>
<QueueLink />

{#snippet hero()}
	{#if episode}
		{const { id, podcast_id, title, duration_ms, progress } = $derived(episode.episode)}
		<Panel
			title="Continue listening"
			icon={Headphones}
			href="/settings/listening"
			link="Listening history"
		>
			<div class="flex gap-5 max-sm:gap-3">
				<div class="size-40 shrink-0 overflow-hidden rounded-lg max-sm:size-28">
					<Cover
						id={podcast_id}
						title={episode.podcast_title}
						cover={episode.cover}
						src="/api/v1/podcasts/{podcast_id}/cover?v={episode.cover?.version}"
					/>
				</div>
				<div class="flex min-w-0 flex-col items-start">
					<p class="line-clamp-2 text-lg leading-snug font-semibold break-words">{title}</p>
					<p class="line-clamp-1 text-soft">{episode.podcast_title}</p>
					<div class="mt-auto w-full max-w-xs">
						{#if duration_ms && progress}
							<p class="mb-1.5 text-sm text-soft">
								{duration(Math.max(duration_ms - progress.position_ms, 0))} left
							</p>
						{/if}
						{#if progress}
							<div class="progress-line">
								<span style:width="{fraction({ ...progress, duration_ms }) * 100}%"></span>
							</div>
						{/if}
					</div>
					<div class="mt-3 flex flex-wrap gap-2">
						<button class="button button-main" onclick={() => player.openEpisode(id)}>
							<Play size={16} fill="currentColor" aria-hidden="true" />Continue
						</button>
						<a href="/podcasts/{podcast_id}" class="button max-sm:hidden">Open podcast</a>
					</div>
				</div>
			</div>
		</Panel>
	{:else if latest}
		<Panel
			title={!current ? 'Latest addition' : reading ? 'Continue reading' : 'Continue listening'}
			icon={!current ? Sparkles : reading ? BookOpen : Headphones}
			href={current && !reading ? '/settings/listening' : undefined}
			link={current && !reading ? 'Listening history' : undefined}
		>
			<div class="flex gap-5 max-sm:gap-3">
				<div
					class="h-40 shrink-0 overflow-hidden rounded-lg max-sm:h-24"
					style:aspect-ratio={latest.cover
						? `${latest.cover.width} / ${latest.cover.height}`
						: latest.kinds.includes('audiobook')
							? '1'
							: '2 / 3'}
				>
					<Cover
						id={latest.id}
						title={latest.title}
						author={names(latest.authors)}
						cover={latest.cover}
					/>
				</div>
				<div class="flex min-w-0 flex-col items-start">
					<p class="line-clamp-2 text-lg leading-snug font-semibold break-words">{latest.title}</p>
					<p class="line-clamp-1 text-soft">{names(latest.authors)}</p>
					{#if current?.progress && current.progress.fraction != null}
						<div class="mt-auto w-full max-w-xs">
							<p class="mb-1.5 text-sm text-soft">
								{Math.round(current.progress.fraction * 100)}% read
							</p>
							<div class="progress-line">
								<span style:width="{fraction(current.progress) * 100}%"></span>
							</div>
						</div>
						<div class="mt-3 flex flex-wrap gap-2">
							<a
								class="button button-main"
								href="/book/{current.id}/read/{current.progress.edition_id}"
							>
								<BookOpen size={16} aria-hidden="true" />Continue
							</a>
							<a href="/book/{current.id}" class="button max-sm:hidden">Open book</a>
						</div>
					{:else if current?.progress}
						{const { edition_id, position_ms, duration_ms } = $derived(current.progress)}
						<div class="mt-auto w-full max-w-xs">
							{#if duration_ms}
								<p class="mb-1.5 text-sm text-soft">{duration(duration_ms - position_ms)} left</p>
							{/if}
							<div class="progress-line">
								<span style:width="{fraction(current.progress) * 100}%"></span>
							</div>
						</div>
						<div class="mt-3 flex flex-wrap gap-2">
							<button
								class="button button-main"
								onclick={() => player.open(current.id, edition_id)}
							>
								<Play size={16} fill="currentColor" aria-hidden="true" />Continue
							</button>
							<a href="/book/{current.id}" class="button max-sm:hidden">Open book</a>
						</div>
					{:else}
						<a href="/book/{latest.id}" class="button button-main mt-auto">Open book</a>
					{/if}
				</div>
			</div>
		</Panel>
	{/if}
{/snippet}

{#snippet collection()}
	<Panel title="Your collection" icon={ChartPie}>
		<p class="text-3xl font-semibold tabular-nums">{total.toLocaleString()}</p>
		<p class="text-soft">{total === 1 ? 'book' : 'books'}</p>
		<ul class="mt-4 flex flex-col gap-3">
			{#each holdings as { label, total: n, href, icon: Icon } (label)}
				<li>
					<a {href} class="flex items-center gap-2 text-sm hover:underline">
						<Icon size={15} class="text-soft" aria-hidden="true" />
						{label}
						<span class="ml-auto tabular-nums">{n.toLocaleString()}</span>
					</a>
					<div class="mt-1.5 h-1.5 overflow-hidden rounded-full bg-line">
						<div class="h-full rounded-full bg-accent" style:width="{(n / total) * 100}%"></div>
					</div>
				</li>
			{/each}
		</ul>
	</Panel>
{/snippet}

{#snippet episodeList(list: typeof data.episodes, label: string, verb: string)}
	<ul aria-label={label}>
		{#each list as other (other.episode.id)}
			<li class="flex items-center gap-3 border-t border-line py-2 first:border-t-0">
				<button
					class="button size-11 shrink-0 rounded-full p-0"
					aria-label="{verb} {other.episode.title}"
					onclick={() => player.openEpisode(other.episode.id)}
				>
					<Play size={16} fill="currentColor" aria-hidden="true" />
				</button>
				<a href="/podcasts/{other.episode.podcast_id}" class="group min-w-0">
					<span class="block truncate font-medium group-hover:underline">
						{other.episode.title}
					</span>
					<span class="block truncate text-sm text-soft">{other.podcast_title}</span>
				</a>
			</li>
		{/each}
	</ul>
{/snippet}

{#snippet alsoStarted()}
	<Panel title="Also started" icon={Headphones}>
		{#if otherBooks.length > 0}
			<Shelf works={otherBooks} single label="Also started" />
		{/if}
		{#if otherEpisodes.length > 0}
			<div class={{ 'mt-4': otherBooks.length > 0 }}>
				{@render episodeList(otherEpisodes, 'Episodes also started', 'Resume')}
			</div>
		{/if}
	</Panel>
{/snippet}

{#snippet favourites()}
	<Panel title={sectionNames.favourites} icon={Users}>
		<p class="mb-3 text-sm text-soft">From the books you have listened to and read.</p>
		<div class="grid gap-x-8 gap-y-4 sm:grid-cols-2">
			{#each people as group (group.param)}
				<div class="min-w-0">
					<h3 class="text-sm font-semibold">{group.title}</h3>
					<ul aria-label="Favourite {group.title.toLowerCase()}">
						{#each group.list as person (person.id)}
							<li class="border-b border-line">
								<a
									class="group flex min-h-11 flex-wrap items-center justify-between gap-x-3 py-1.5"
									href="/library?{group.param}={person.id}"
								>
									<span class="min-w-0 font-medium break-words group-hover:underline">
										{person.name}
									</span>
									<span class="text-sm text-soft">
										{count(person.yours, 'book')} of yours{person.more > 0
											? `, ${person.more.toLocaleString()} more`
											: ''}
									</span>
								</a>
							</li>
						{/each}
					</ul>
				</div>
			{/each}
		</div>
	</Panel>
{/snippet}

{#snippet lists()}
	<Panel title={sectionNames.lists} icon={ListMusic} href="/lists" link="All lists">
		<ul
			aria-label={sectionNames.lists}
			class="grid grid-cols-[repeat(auto-fill,minmax(min(100%,16rem),1fr))] gap-x-6"
		>
			{#each data.playlists as list (list.id)}
				<li class="border-b border-line">
					<a class="group flex min-h-11 items-center justify-between gap-3" href="/lists/{list.id}">
						<span class="min-w-0 font-medium break-words group-hover:underline">{list.name}</span>
						<span class="shrink-0 text-sm text-soft">
							{count(list.edition_ids.length, 'book')}
						</span>
					</a>
				</li>
			{/each}
			{#each data.smart as list (list.id)}
				<li class="border-b border-line">
					<a
						class="group flex min-h-11 items-center justify-between gap-3"
						href="/lists/smart/{list.id}"
					>
						<span class="min-w-0 font-medium break-words group-hover:underline">{list.name}</span>
						<span class="shrink-0 text-sm text-soft">Smart collection</span>
					</a>
				</li>
			{/each}
		</ul>
	</Panel>
{/snippet}

{#if data.libraries.length === 0 && data.episodes.length === 0 && data.newEpisodes.length === 0}
	<div class="max-w-lg py-16">
		<h1 class="title-page">
			{isAdmin ? 'Your shelves are empty' : 'Nothing is shared with you yet'}
		</h1>
		{#if isAdmin}
			<p class="mt-3 text-soft">
				Point Shelfphonic at a folder of audiobooks or ebooks. It reads the files where they are and
				never changes them.
			</p>
			<a href="/settings/libraries" class="button button-main mt-6">Add a library</a>
		{:else}
			<p class="mt-3 text-soft">
				Ask the person who runs this server to give you access to a library.
			</p>
		{/if}
	</div>
{:else if nothingYet}
	<div class="max-w-lg py-16">
		<h1 class="title-page">No books yet</h1>
		<p class="mt-3 text-soft">
			{isAdmin
				? 'A scan may still be running, or the folder holds no supported files.'
				: 'Books appear here as soon as they are added.'}
		</p>
		{#if isAdmin}<a href="/activity" class="button mt-6">See scans</a>{/if}
	</div>
{:else}
	<div class="mb-5 flex flex-wrap items-center justify-between gap-3">
		<h1 class="title-page min-w-0 break-words">
			{greeting}, <span class="text-accent">{session.user?.username}</span>
		</h1>
		<button
			class="button"
			bind:this={arrangeButton}
			aria-expanded={arranging}
			onclick={() => (arranging = !arranging)}
		>
			<SlidersHorizontal size={16} aria-hidden="true" />Arrange
		</button>
	</div>
	{#if arranging}
		<HomeLayout sections={data.sections} onclose={arranged} />
	{/if}
	<div class={{ 'mb-4 flex flex-wrap items-center gap-3': turnedDown }}>
		<!-- Always there, so that what appears in it is read out. -->
		<p class="min-w-0 break-words" role="status">
			{turnedDown ? `${turnedDown.title} won’t be suggested to you.` : ''}
		</p>
		{#if turnedDown}
			<button
				class="button"
				bind:this={undoButton}
				disabled={turning.busy}
				onclick={() => undo(turnedDown!)}
			>
				Undo
			</button>
			<button class="button" onclick={() => (turnedDown = undefined)}>Close</button>
		{/if}
	</div>
	{#if turning.error}<div class="mb-4"><Notice>{turning.error}</Notice></div>{/if}
	{#if sections.length === 0}
		<p class="max-w-lg text-soft">
			Every section with something in it is hidden. Choose “Arrange” to show some.
		</p>
	{/if}
	<div class="flex flex-wrap gap-4">
		{#each sections as section (section.id)}
			<!-- The first two share a row when they follow one another. -->
			<div
				class={[
					'min-w-0 [&>.panel]:h-full',
					section.id === 'continue'
						? 'flex-[3_1_26rem] max-sm:basis-full'
						: section.id === 'collection'
							? 'flex-[2_1_17rem] max-sm:basis-full'
							: 'basis-full'
				]}
			>
				{#if section.id === 'continue'}
					{@render hero()}
				{:else if section.id === 'collection'}
					{@render collection()}
				{:else if section.id === 'also_started'}
					{@render alsoStarted()}
				{:else if section.id === 'next_in_series'}
					<Panel title={sectionNames.next_in_series} icon={LibraryBig}>
						<Shelf
							works={data.nextInSeries.map((n) => n.work)}
							notes={seriesNotes}
							single
							label={sectionNames.next_in_series}
						/>
					</Panel>
				{:else if section.id === 'recommended'}
					<Panel title={sectionNames.recommended} icon={Sparkles}>
						<Shelf
							works={data.recommended.map((r) => r.work)}
							notes={reasons}
							{dismiss}
							single
							label={sectionNames.recommended}
						/>
					</Panel>
				{:else if section.id === 'new_episodes'}
					<Panel title={sectionNames.new_episodes} icon={Podcast} href="/podcasts" link="Podcasts">
						{@render episodeList(data.newEpisodes, 'New podcast episodes', 'Play')}
					</Panel>
				{:else if section.id === 'recently_added'}
					<Panel
						title={sectionNames.recently_added}
						icon={LibraryBig}
						href="/library?sort=added&order=desc"
						link="See {count(total, 'book')}"
					>
						<Shelf works={data.all.items} single label={sectionNames.recently_added} />
					</Panel>
				{:else if section.id === 'favourites'}
					{@render favourites()}
				{:else if section.id === 'lists'}
					{@render lists()}
				{:else}
					<div class="flex flex-col gap-4">
						{#each data.rows as row (row.name)}
							{#if row.page && row.page.total > 0}
								<Panel
									title={row.name}
									icon={row.name === 'Audiobooks'
										? Headphones
										: row.name === 'Ebooks'
											? BookOpen
											: LibraryBig}
									href={row.href}
									link="See {count(row.page.total, 'book')}"
								>
									<Shelf works={row.page.items} single label={row.name} />
								</Panel>
							{/if}
						{/each}
					</div>
				{/if}
			</div>
		{/each}
	</div>
{/if}
