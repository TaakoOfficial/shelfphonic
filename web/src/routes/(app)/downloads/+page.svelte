<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { BookOpen, Play } from '@lucide/svelte';
	import Confirm from '#lib/components/Confirm.svelte';
	import Cover from '#lib/components/Cover.svelte';
	import KeptStatus from '#lib/components/KeptStatus.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import QueueLink from '#lib/components/QueueLink.svelte';
	import { bytes, count } from '#lib/format.ts';
	import { downloads } from '#lib/offline/downloads.svelte.ts';
	import * as store from '#lib/offline/store.ts';
	import type { Item } from '#lib/offline/store.ts';
	import { player } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	const KINDS = { audiobook: 'Audiobook', ebook: 'Ebook', episode: 'Podcast episode' };

	let confirm = $state<Confirm>();
	let space = $state.raw<{ usage: number; quota: number } | null>(null);
	let lasting = $state(true);
	let connected = $state(navigator.onLine);
	const away = $derived(session.offline || !connected);
	/** Copies the browser has taken something from. */
	let damaged = $state.raw<string[]>([]);

	// Looked at again whenever something is added, finished or removed.
	const changed = $derived(downloads.list.map((i) => `${i.id}:${i.state}`).join());
	$effect(() => {
		void changed;
		void look();
	});

	async function look() {
		if (!downloads.supported) return;
		const [estimate, persisted] = await Promise.all([
			navigator.storage.estimate(),
			navigator.storage.persisted?.() ?? Promise.resolve(false)
		]);
		space = { usage: estimate.usage ?? 0, quota: estimate.quota ?? 0 };
		lasting = persisted;
		const found: string[] = [];
		for (const item of downloads.list) {
			if (item.state === 'done' && !(await store.intact(item.id).catch(() => true))) {
				found.push(item.id);
			}
		}
		damaged = found;
	}

	async function again({ id, kind, page, title, by }: Item) {
		await downloads.remove(id);
		await downloads.keep({ id, kind, page, title, by });
	}

	const pageOf = (item: Item) =>
		item.kind === 'episode' ? `/podcasts/${item.page}` : `/book/${item.page}`;
	const coverOf = (item: Item) => (item.episode ? item.episode.cover : item.work?.cover);
</script>

<svelte:window ononline={() => (connected = true)} onoffline={() => (connected = false)} />

<svelte:head><title>On this device – {instance.name}</title></svelte:head>
<QueueLink />

<div class="flex flex-wrap items-center justify-between gap-4">
	<h1 class="title-page">On this device</h1>
	{#if downloads.list.length > 0}
		<button class="button button-danger" onclick={() => confirm?.open()}>Remove all</button>
	{/if}
</div>
<p class="mt-2 max-w-[68ch] text-soft">
	Books and episodes kept in this browser, to play and read without a connection. They are yours
	alone here: signing out removes them.
</p>

{#if !downloads.supported}
	<div class="mt-6">
		<Notice>
			This browser can't keep files from this address. It needs HTTPS, unless you use the computer
			running Shelfphonic.
		</Notice>
	</div>
{:else}
	{#if downloads.error}<div class="mt-6"><Notice>{downloads.error}</Notice></div>{/if}
	{#if space}
		<p class="mt-4 text-sm text-soft" data-testid="space">
			{bytes(space.usage)} used of the {bytes(space.quota)} this browser allows.
			{#if !lasting && downloads.list.length > 0}
				The browser may remove what is kept if the device runs short of space.
			{/if}
		</p>
	{/if}

	{#if downloads.removed.length > 0}
		<section class="panel mt-5 p-4" aria-labelledby="removed-heading">
			<h2 id="removed-heading" class="title-section">Removed from this device</h2>
			<ul class="mt-2">
				{#each downloads.removed as entry, i (i)}
					<li><span class="font-medium">{entry.title}.</span> {entry.why}</li>
				{/each}
			</ul>
			<button class="button mt-3" onclick={() => downloads.dismiss()}>Dismiss</button>
		</section>
	{/if}

	{#if !downloads.ready}
		<p class="mt-8 text-soft" role="status">Looking…</p>
	{:else if downloads.list.length === 0}
		<p class="mt-8 max-w-[68ch]">
			Nothing is kept here yet.
			{#if session.user?.can_download}
				Open a book or a podcast and choose <strong>Keep on this device</strong>.
			{:else}
				Keeping a copy needs the permission to download files, which your account doesn't have. An
				administrator can give it to you.
			{/if}
		</p>
	{:else}
		<p class="mt-6 border-b border-line pb-2 text-soft">
			{count(downloads.list.length, 'item')},
			{bytes(downloads.list.reduce((sum, item) => sum + item.got, 0))}
		</p>
		<ul aria-label="Kept on this device">
			{#each downloads.list as item (item.id)}
				<li class="flex items-start gap-4 border-b border-line py-4">
					<span class="size-16 shrink-0 overflow-hidden rounded-md text-[0.45rem]">
						{#key `${item.id}:${item.state}`}
							<Cover
								id={item.page}
								title={item.title}
								author={item.by}
								cover={coverOf(item)}
								large
								src={item.episode?.cover
									? `/api/v1/podcasts/${item.page}/cover?size=large&v=${item.episode.cover.version}`
									: undefined}
							/>
						{/key}
					</span>
					<div class="min-w-0 flex-1">
						<h2 class="font-medium break-words">
							<!-- Without a connection only a finished book has a page to show. -->
							{#if away && (item.kind === 'episode' || item.state !== 'done')}
								{item.title}
							{:else}
								<a class="link" href={pageOf(item)}>{item.title}</a>
							{/if}
						</h2>
						<p class="text-sm break-words text-soft">
							{KINDS[item.kind]}{item.by ? `, ${item.by}` : ''}
						</p>
						<div class="mt-2 flex flex-col gap-2">
							{#if damaged.includes(item.id)}
								<p class="text-sm text-warn" role="alert">
									The browser has removed part of this copy, usually to free space.
								</p>
								{#if !away}
									<button class="button self-start" onclick={() => again(item)}>
										Download again<span class="sr-only">{item.title}</span>
									</button>
								{/if}
							{:else if item.state === 'done'}
								<div class="flex flex-wrap gap-2">
									{#if item.kind === 'ebook'}
										<a class="button button-main" href="/book/{item.page}/read/{item.id}">
											<BookOpen size={16} aria-hidden="true" />Read
											<span class="sr-only">{item.title}</span>
										</a>
									{:else}
										<button
											class="button button-main"
											onclick={() =>
												item.kind === 'episode'
													? player.openEpisode(item.id)
													: player.open(item.page, item.id)}
										>
											<Play size={16} fill="currentColor" aria-hidden="true" />Play
											<span class="sr-only">{item.title}</span>
										</button>
									{/if}
								</div>
							{/if}
							<KeptStatus {item} />
						</div>
					</div>
				</li>
			{/each}
		</ul>
	{/if}
{/if}

<Confirm
	bind:this={confirm}
	title="Remove everything kept here?"
	body="The copies on this device are removed. Nothing on the server changes, and your places are kept."
	action="Remove all"
	onconfirm={() => downloads.removeAll()}
/>
