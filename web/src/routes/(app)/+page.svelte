<script lang="ts">
	import { Play, BookOpen, ChartPie, Headphones, LibraryBig, Sparkles } from '@lucide/svelte';
	import Cover from '#lib/components/Cover.svelte';
	import Panel from '#lib/components/Panel.svelte';
	import QueueLink from '#lib/components/QueueLink.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import { count, duration, fraction, names } from '#lib/format.ts';
	import { player } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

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
</script>

<svelte:head><title>Home – Shelfphonic</title></svelte:head>
<QueueLink />

{#if data.libraries.length === 0 && data.episodes.length === 0}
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
{:else if total === 0 && data.episodes.length === 0}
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
	<h1 class="title-page mb-5">
		{greeting}, <span class="text-accent">{session.user?.username}</span>
	</h1>
	<div class="grid gap-4 lg:grid-cols-[3fr_2fr]">
		{#if episode}
			{const { id, podcast_id, title, duration_ms, progress } = $derived(episode.episode)}
			<Panel
				title="Continue listening"
				icon={Headphones}
				href="/settings/listening"
				link="Listening history"
			>
				<div class="flex gap-5">
					<div class="size-40 shrink-0 overflow-hidden rounded-lg max-sm:size-28">
						<Cover
							id={podcast_id}
							title={episode.podcast_title}
							cover={episode.cover}
							src="/api/v1/podcasts/{podcast_id}/cover?v={episode.cover?.version}"
						/>
					</div>
					<div class="flex min-w-0 flex-col items-start">
						<p class="line-clamp-2 text-lg leading-snug font-semibold">{title}</p>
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
				<div class="flex gap-5">
					<div
						class="h-40 shrink-0 overflow-hidden rounded-lg"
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
						<p class="line-clamp-2 text-lg leading-snug font-semibold">{latest.title}</p>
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
		{#if total > 0}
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
		{/if}
	</div>
	<div class="mt-4 flex flex-col gap-4">
		{#if otherBooks.length > 0 || otherEpisodes.length > 0}
			<Panel title="Also started" icon={Headphones}>
				{#if otherBooks.length > 0}
					<Shelf works={otherBooks} single label="Also started" />
				{/if}
				{#if otherEpisodes.length > 0}
					<ul aria-label="Episodes also started" class={{ 'mt-4': otherBooks.length > 0 }}>
						{#each otherEpisodes as other (other.episode.id)}
							<li class="flex items-center gap-3 border-t border-line py-2 first:border-t-0">
								<button
									class="button size-11 shrink-0 rounded-full p-0"
									aria-label="Resume {other.episode.title}"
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
				{/if}
			</Panel>
		{/if}
		{#each [{ name: 'Recently added', href: '/library?sort=added&order=desc', page: data.all }, ...data.rows] as row (row.name)}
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
