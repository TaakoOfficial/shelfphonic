<script lang="ts">
	import { untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import {
		Activity,
		BookOpen,
		BookPlus,
		ChartColumn,
		Folder,
		HardDriveDownload,
		Headphones,
		House,
		Inbox,
		Layers,
		LibraryBig,
		ListMusic,
		ListOrdered,
		NotebookPen,
		PanelLeft,
		Podcast,
		Search,
		Settings,
		Users
	} from '@lucide/svelte';
	import Player from '#lib/components/Player.svelte';
	import { instance } from '#lib/instance.svelte.ts';
	import { picked } from '#lib/matching.svelte.ts';
	import { downloads } from '#lib/offline/downloads.svelte.ts';
	import { sync } from '#lib/offline/sync.svelte.ts';
	import { outbox } from '#lib/outbox.ts';
	import { player } from '#lib/player.svelte.ts';
	import { queue } from '#lib/queue.svelte.ts';
	import { requests } from '#lib/requests.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data, children } = $props();

	const links = [
		{ href: '/', label: 'Home', icon: House },
		{ href: '/library', label: 'Library', icon: LibraryBig },
		{ href: '/series', label: 'Series', icon: Layers },
		{ href: '/authors', label: 'Authors', icon: Users },
		{ href: '/podcasts', label: 'Podcasts', icon: Podcast },
		{ href: '/lists', label: 'Lists', icon: ListMusic }
	];
	const isCurrent = (href: string) =>
		href === '/' ? page.url.pathname === '/' : page.url.pathname.startsWith(href);

	const formats = [
		{ kind: 'audiobook', label: 'Audiobooks', icon: Headphones },
		{ kind: 'ebook', label: 'Ebooks', icon: BookOpen }
	];
	/** A book being read has the screen to itself. */
	const reading = $derived(page.route.id?.includes('/read/') ?? false);
	const filteredBy = (key: string, value: string) =>
		page.url.pathname === '/library' && page.url.searchParams.get(key) === value;

	let folded = $state(localStorage.getItem('sidebar') === 'folded');
	function fold() {
		folded = !folded;
		localStorage.setItem('sidebar', folded ? 'folded' : 'open');
	}

	let field = $state<HTMLInputElement>();
	function shortcut(event: KeyboardEvent) {
		if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
			event.preventDefault();
			field?.focus();
			field?.select();
		}
	}

	// Follows the address, and takes what is typed until the address next changes.
	let query = $derived(
		page.url.pathname === '/library' ? (page.url.searchParams.get('q') ?? '') : ''
	);

	function search(event: SubmitEvent) {
		event.preventDefault();
		const q = query.trim();
		void goto(q ? `/library?q=${encodeURIComponent(q)}` : '/library');
	}

	// Asked again on each page, so that the numbers keep up without a timer.
	const admin = $derived(session.user?.role === 'admin');
	const route = $derived(page.url.pathname);
	$effect(() => {
		if (session.user && route) void requests.refresh(admin);
		// Marks made without a connection go as soon as there is one.
		if (session.user && route && connected) void untrack(() => sync.flush());
	});
	const waiting = $derived(admin ? requests.waiting : 0);
	const unread = $derived(requests.unread);
	const news = $derived(waiting + unread);
	const newsLabel = $derived(
		['Requests', waiting && `${waiting} waiting`, unread && `${unread} answered`]
			.filter(Boolean)
			.join(', ')
	);

	let connected = $state(navigator.onLine);

	// The session can end while a page is open, for example from another device.
	$effect(() => {
		// What is kept is checked against what the account may still have, and what stopped for
		// want of a connection carries on.
		if (session.user) void outbox.flush().then(() => untrack(() => downloads.reconnected()));
		else {
			player.close();
			picked.clear();
			requests.unread = 0;
			void goto(`/login?next=${encodeURIComponent(location.pathname + location.search)}`);
		}
	});
</script>

<svelte:window
	onkeydown={shortcut}
	ononline={() => (connected = true)}
	onoffline={() => (connected = false)}
/>

{#if reading}
	{@render children()}
{:else}
	<a
		href="#content"
		class="button button-main fixed top-2 left-2 z-20 -translate-y-20 focus:translate-y-0"
	>
		Skip to content
	</a>

	<div class={['frame', { folded, listening: player.loaded }]}>
		<aside class="sidebar">
			<a
				href="/"
				class="flex items-center gap-2.5 px-3 pt-1 pb-4 font-serif text-lg font-semibold"
				aria-label="{instance.name} home"
			>
				<img src={instance.logo} alt="" width="30" height="30" class="size-7.5 object-contain" />
				<span class="min-w-0 truncate">{instance.name}</span>
			</a>
			<nav aria-label="Main">
				{#each links as { href, label, icon: Icon } (href)}
					<a
						{href}
						class="item"
						aria-current={isCurrent(href) && !(href === '/library' && page.url.search)
							? 'page'
							: undefined}
					>
						<Icon size={18} aria-hidden="true" />
						{label}
					</a>
				{/each}
				<a href="/queue" class="item" aria-current={isCurrent('/queue') ? 'page' : undefined}>
					<ListOrdered size={18} aria-hidden="true" />
					Play queue
					{#if queue.items.length > 0}<span class="count">{queue.items.length}</span>{/if}
				</a>
				<a href="/notes" class="item" aria-current={isCurrent('/notes') ? 'page' : undefined}>
					<NotebookPen size={18} aria-hidden="true" />
					Notes
				</a>
				<h2 class="group">Formats</h2>
				{#each formats as { kind, label, icon: Icon } (kind)}
					<a
						href="/library?kind={kind}"
						class="item"
						aria-current={filteredBy('kind', kind) ? 'page' : undefined}
					>
						<Icon size={18} aria-hidden="true" />
						{label}
					</a>
				{/each}
				{#if data.libraries.length > 0}
					<h2 class="group">Libraries</h2>
					{#each data.libraries as library (library.id)}
						<a
							href="/library?library={library.id}"
							class="item"
							aria-current={filteredBy('library', library.id) ? 'page' : undefined}
						>
							<Folder size={18} class="shrink-0" aria-hidden="true" />
							<span class="truncate">{library.name}</span>
							<span class="count">{library.work_count.toLocaleString()}</span>
						</a>
					{/each}
				{/if}
			</nav>
		</aside>

		<div class="min-w-0">
			<header class="panel bar">
				<button
					class="icon fold"
					onclick={fold}
					aria-label="Sidebar"
					aria-expanded={!folded}
					title="Sidebar"
				>
					<PanelLeft size={19} />
				</button>
				<a
					href="/"
					class={['shrink-0 pl-2 md:hidden', { spare: waiting }]}
					aria-label="{instance.name} home"
				>
					<img src={instance.logo} alt="" width="30" height="30" class="size-7.5 object-contain" />
				</a>
				<form role="search" class="relative w-full max-w-sm" onsubmit={search}>
					<Search size={17} class="absolute top-3.5 left-3 text-soft" aria-hidden="true" />
					<input
						type="search"
						class="field pl-9"
						placeholder="Title, person, series, ISBN"
						aria-label="Search your books"
						aria-keyshortcuts="Control+K Meta+K"
						bind:value={query}
						bind:this={field}
					/>
				</form>
				<div class="ml-auto flex shrink-0 items-center">
					{#if session.user?.role === 'admin'}
						<a href="/activity" class="icon" aria-label="Activity" title="Activity">
							<Activity size={19} />
						</a>
					{/if}
					{#if session.user?.can_add_books}
						<a href="/add" class="icon add" aria-label="Add books" title="Add books">
							<BookPlus size={19} />
						</a>
					{/if}
					<a
						href="/requests"
						class={['icon relative', { add: !news }]}
						aria-label={newsLabel}
						title="Requests"
					>
						<Inbox size={19} />
						{#if news}
							<span class="badge" aria-hidden="true">{news > 99 ? '99+' : news}</span>
						{/if}
					</a>
					<a href="/downloads" class="icon" aria-label="On this device" title="On this device">
						<HardDriveDownload size={19} />
					</a>
					<a href="/statistics" class="icon" aria-label="Statistics" title="Statistics">
						<ChartColumn size={19} />
					</a>
					<a href="/settings" class="icon" aria-label="Settings" title="Settings">
						<Settings size={19} />
					</a>
				</div>
			</header>

			<main
				id="content"
				tabindex="-1"
				class={[
					'px-1 pt-6 outline-none md:px-2',
					player.loaded || player.error ? 'pb-56 md:pb-40' : 'pb-28 md:pb-12'
				]}
			>
				{#if session.user?.needs_two_factor}
					<p class="panel mb-4 px-4 py-3" role="status">
						This server asks administrators for a second step. Turn on two-step sign-in in
						<a class="link underline" href="/settings">your account</a>, or sign in with a passkey.
						Until then you can use the library but not manage it.
					</p>
				{/if}
				{#if instance.transferExceeded}
					<p class="panel mb-4 px-4 py-3" role="status">
						This month's transfer allowance is used up, so books and audio aren't being sent until
						next month or until your host raises it.
						{#if instance.supportUrl}
							<a class="link underline" href={instance.supportUrl} rel="noreferrer">
								Contact support
							</a>
						{/if}
					</p>
				{/if}
				{#if session.offline || !connected}
					<p class="panel mb-4 px-4 py-3" role="status">
						You're offline. Only what is <a class="link underline" href="/downloads">
							kept on this device
						</a>
						can be played and read. Your places, notes and bookmarks are sent when the connection returns.
					</p>
				{/if}
				{@render children()}
			</main>
		</div>
	</div>
{/if}

<Player />

{#if !reading}
	<nav aria-label="Main" class="tabs">
		{#each links as { href, label, icon: Icon } (href)}
			<a {href} aria-current={isCurrent(href) ? 'page' : undefined}>
				<Icon size={20} aria-hidden="true" />
				{label}
			</a>
		{/each}
	</nav>
{/if}

<style>
	.frame {
		padding: 0.5rem;
	}
	.sidebar {
		display: none;
	}
	.bar {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		padding: 0.375rem;
	}
	.icon {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		flex: none;
		place-items: center;
		border-radius: 0.5rem;
		color: var(--soft);
	}
	.fold {
		display: none;
	}
	/* Leaves the search box room on a phone. */
	@media (max-width: 30rem) {
		.icon {
			width: 2.25rem;
		}
		.add {
			display: none;
		}
		/* Home is in the tabs below, so the mark makes way for the requests that need looking at. */
		.spare {
			display: none;
		}
	}
	.badge {
		position: absolute;
		top: 0.125rem;
		right: 0;
		min-width: 1.125rem;
		border-radius: 999px;
		background: var(--accent);
		padding: 0 0.25rem;
		color: var(--on-accent);
		font-size: 0.6875rem;
		font-weight: 600;
		line-height: 1.125rem;
		text-align: center;
	}
	.icon:hover {
		background: var(--raised);
		color: var(--ink);
	}
	.item {
		display: flex;
		min-height: 2.25rem;
		align-items: center;
		gap: 0.75rem;
		border: 1px solid transparent;
		border-radius: 0.5rem;
		padding: 0.25rem 0.75rem;
		font-size: 0.9375rem;
	}
	.item:hover {
		background: var(--raised);
	}
	.item[aria-current] {
		border-color: color-mix(in srgb, var(--accent) 45%, transparent);
		background: color-mix(in srgb, var(--accent) 14%, var(--panel));
		color: var(--accent);
	}
	.group {
		margin: 1rem 0 0.375rem;
		border-top: 1px solid var(--line);
		padding: 1rem 0.75rem 0;
		color: var(--soft);
		font-size: 0.75rem;
		font-weight: 600;
		letter-spacing: 0.08em;
		text-transform: uppercase;
	}
	.count {
		margin-left: auto;
		border-radius: 999px;
		background: var(--raised);
		padding: 0.0625rem 0.5rem;
		color: var(--ink);
		font-size: 0.75rem;
		font-variant-numeric: tabular-nums;
	}
	.tabs {
		position: fixed;
		z-index: 10;
		inset: auto 0 0;
		display: flex;
		border-top: 1px solid var(--line);
		background: var(--panel);
		padding-bottom: env(safe-area-inset-bottom);
	}
	.tabs a {
		display: flex;
		flex: 1;
		flex-direction: column;
		align-items: center;
		gap: 0.125rem;
		padding: 0.625rem 0.25rem;
		color: var(--soft);
		font-size: 0.8125rem;
		font-weight: 500;
	}
	.tabs a[aria-current] {
		color: var(--accent);
	}
	@media (min-width: 48rem) {
		.tabs {
			display: none;
		}
		.frame {
			display: grid;
			grid-template-columns: 14.5rem minmax(0, 1fr);
			gap: 1rem;
		}
		.fold {
			display: grid;
		}
		.folded {
			grid-template-columns: minmax(0, 1fr);
		}
		.sidebar {
			position: sticky;
			top: 0.5rem;
			display: block;
			height: calc(100dvh - 1rem);
			overflow-y: auto;
			border: 1px solid var(--line);
			border-radius: 0.875rem;
			background: var(--panel);
			padding: 0.75rem;
			scrollbar-width: thin;
			scrollbar-color: var(--line) transparent;
		}
		.listening .sidebar {
			height: calc(100dvh - 7.75rem);
		}
		.folded .sidebar {
			display: none;
		}
	}
</style>
