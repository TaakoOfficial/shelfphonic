<script lang="ts">
	import { BookOpen, ChartPie, Headphones, LibraryBig, Sparkles } from '@lucide/svelte';
	import Cover from '#lib/components/Cover.svelte';
	import Panel from '#lib/components/Panel.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import { count, names } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data } = $props();
	const total = $derived(data.all.total);
	const latest = $derived(data.all.items[0]);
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

{#if data.libraries.length === 0}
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
{:else if total === 0}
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
		{#if latest}
			<Panel title="Latest addition" icon={Sparkles}>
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
						<a href="/book/{latest.id}" class="button button-main mt-auto">Open book</a>
					</div>
				</div>
			</Panel>
		{/if}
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
	</div>
	<div class="mt-4 flex flex-col gap-4">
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
