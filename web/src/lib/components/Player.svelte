<script lang="ts">
	import {
		ChevronDown,
		ChevronUp,
		List,
		ListOrdered,
		LoaderCircle,
		Maximize,
		Moon,
		Pause,
		Play,
		RotateCcw,
		RotateCw,
		SkipBack,
		SkipForward,
		Volume2,
		X
	} from '@lucide/svelte';
	import { invalidateAll } from '$app/navigation';
	import { names, timestamp } from '#lib/format.ts';
	import { outbox } from '#lib/outbox.ts';
	import { BACK, FORWARD, player } from '#lib/player.svelte.ts';
	import { queue } from '#lib/queue.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import Bookmarks from './Bookmarks.svelte';
	import Cover from './Cover.svelte';

	/** Puts the video on the page. It stays there, shown or not, so that it is never cut off. */
	function screen(node: HTMLElement) {
		const video = player.screen;
		video.setAttribute('aria-label', 'Episode video');
		node.append(video);
		// In full screen its own controls take over, and a click is theirs.
		const clicked = () => document.fullscreenElement !== video && player.toggle();
		const changed = () => (video.controls = document.fullscreenElement === video);
		video.addEventListener('click', clicked);
		document.addEventListener('fullscreenchange', changed);
		return () => {
			video.removeEventListener('click', clicked);
			document.removeEventListener('fullscreenchange', changed);
		};
	}

	function fullScreen() {
		// An iPhone only offers this to the video itself, under another name.
		const video: HTMLVideoElement & { webkitEnterFullscreen?: () => void } = player.screen;
		if (video.requestFullscreen) void video.requestFullscreen();
		else video.webkitEnterFullscreen?.();
	}

	let hidden = $state(false);
	/** How tall the player is, which the video sits above. */
	let height = $state(0);

	const RATES = [0.75, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];
	/** What is in the player, book or episode, and where it has its page. */
	const now = $derived.by(() => {
		if (player.episode) {
			const { episode, podcast_title, cover } = player.episode;
			return {
				id: episode.podcast_id,
				href: `/podcasts/${episode.podcast_id}`,
				title: episode.title,
				by: podcast_title,
				cover,
				art: cover ? `/api/v1/podcasts/${episode.podcast_id}/cover?v=${cover.version}` : undefined
			};
		}
		const work = player.work;
		if (!work) return null;
		return {
			id: work.id,
			href: `/book/${work.id}`,
			title: work.title,
			by: player.chapters.length > 1 ? player.chapter?.title : names(work.authors),
			cover: work.cover,
			art: undefined
		};
	});

	/** Where the slider is held, until it is let go. */
	let held = $state<number | null>(null);
	const shown = $derived(held ?? player.position);
	let more = $state(false);
	let list = $state<HTMLElement>();

	const sleepValue = $derived(
		player.sleep === 'chapter' ? 'chapter' : player.sleep === null ? '' : 'timed'
	);
	const sleepMinutes = $derived(
		// Reads the position, so that it counts down while playing.
		typeof player.sleep === 'number' && player.position >= 0
			? Math.max(1, Math.ceil((player.sleep - Date.now()) / 60_000))
			: 0
	);
	const waiting = $derived(queue.items.length);
	/** What is about to start. Anything put in the queue meanwhile goes before the series. */
	const next = $derived(
		player.upNext &&
			(queue.items[0]
				? { from: 'your queue', title: queue.items[0].title }
				: {
						from: `${player.upNext.series}, number ${player.upNext.sequence}`,
						title: player.upNext.title
					})
	);
	/** The page behind may still show the old position. */
	async function close() {
		player.close();
		await outbox.flush();
		await invalidateAll();
	}
	function setSleep(value: string) {
		if (value === 'timed') return;
		player.sleep =
			value === 'chapter' ? 'chapter' : value ? Date.now() + Number(value) * 60_000 : null;
	}
</script>

<section
	class={['panel screen', { away: !player.watching || !now }]}
	style:--player="{height}px"
	aria-label="Video"
>
	<div class="flex justify-end gap-1">
		<button class="button small" onclick={() => (hidden = !hidden)}>
			{hidden ? 'Show video' : 'Hide video'}
		</button>
		{#if !hidden}
			<button class="button small" onclick={fullScreen}>
				<Maximize size={14} aria-hidden="true" />Full screen
			</button>
		{/if}
	</div>
	<div class={['picture', { away: hidden }]} {@attach screen}></div>
</section>

{#if now || player.error}
	<section class="panel player" aria-label="Player" bind:offsetHeight={height}>
		{#if player.error}
			<p class="flex flex-wrap items-center gap-x-4 gap-y-1 pb-2 text-danger" role="alert">
				{player.error}
				{#if player.unplayable && session.user?.can_download}
					<a
						class="link"
						href="/api/v1/files/{player.unplayable.id}/content"
						download={player.unplayable.name}
					>
						Download it instead
					</a>
				{/if}
				{#if !now}
					<button class="button ml-auto" onclick={close}>Close</button>
				{/if}
			</p>
		{/if}
		{#if now}
			{#if player.note}
				<div class="flex items-center gap-3 pb-2 text-sm">
					<p class="min-w-0 flex-1 break-words" role="status">{player.note}</p>
					<button class="button" onclick={() => (player.note = '')}>Dismiss</button>
				</div>
			{/if}
			<!-- Always there, so that what appears in it is read out. -->
			<div role="status">
				{#if next}
					<p class="pb-1 break-words">
						<span class="block text-sm text-soft">Next, from {next.from}</span>
						<span class="font-medium">{next.title}</span>
					</p>
				{/if}
			</div>
			{#if next}
				<div class="flex flex-wrap items-center gap-2 pb-2">
					<button class="button button-main" onclick={() => player.playUpNext()}>Play now</button>
					<button class="button" onclick={() => player.stay()}>Don't play</button>
					<span class="text-sm text-soft tabular-nums">Starts in {player.upNextIn} s</span>
				</div>
			{/if}
			<div class="flex items-center gap-3 text-sm text-soft tabular-nums">
				<span>{timestamp(shown)}</span>
				<input
					type="range"
					class="slider"
					min="0"
					max={player.duration}
					step="1000"
					value={shown}
					aria-label="Position"
					aria-valuetext="{timestamp(shown)} of {timestamp(player.duration)}"
					oninput={(e) => (held = e.currentTarget.valueAsNumber)}
					onchange={(e) => {
						player.seek(e.currentTarget.valueAsNumber);
						held = null;
					}}
				/>
				<span aria-label="Time left">-{timestamp(player.duration - shown)}</span>
			</div>

			<div class="row">
				<a href={now.href} class="flex min-w-0 items-center gap-3">
					<span class="size-12 shrink-0 overflow-hidden rounded-md text-[0.4rem]">
						<Cover id={now.id} title={now.title} cover={now.cover} src={now.art} />
					</span>
					<span class="min-w-0">
						<span class="block truncate font-medium">{now.title}</span>
						<span class="block truncate text-sm text-soft">
							{now.by}
						</span>
					</span>
				</a>

				<div class="flex items-center justify-center">
					{#if player.chapters.length > 1}
						<button
							class="icon wide"
							onclick={() => player.previousChapter()}
							aria-label="Previous chapter"
							title="Previous chapter"
						>
							<SkipBack size={20} />
						</button>
					{/if}
					<button
						class="icon"
						onclick={() => player.skip(-BACK)}
						aria-label="Back {BACK / 1000} seconds"
						title="Back {BACK / 1000} seconds"
					>
						<RotateCcw size={20} />
					</button>
					<button
						class="play"
						onclick={() => player.toggle()}
						aria-label={player.playing ? 'Pause' : 'Play'}
					>
						{#if player.playing && player.loading}
							<LoaderCircle size={22} class="animate-spin" />
						{:else if player.playing}
							<Pause size={22} fill="currentColor" />
						{:else}
							<Play size={22} fill="currentColor" />
						{/if}
					</button>
					<button
						class="icon"
						onclick={() => player.skip(FORWARD)}
						aria-label="Forward {FORWARD / 1000} seconds"
						title="Forward {FORWARD / 1000} seconds"
					>
						<RotateCw size={20} />
					</button>
					{#if player.chapters.length > 1}
						<button
							class="icon wide"
							onclick={() => player.nextChapter()}
							aria-label="Next chapter"
							title="Next chapter"
						>
							<SkipForward size={20} />
						</button>
					{/if}
					<button
						class="icon narrow"
						onclick={() => (more = !more)}
						aria-expanded={more}
						aria-label="More controls"
					>
						{#if more}<ChevronDown size={20} />{:else}<ChevronUp size={20} />{/if}
					</button>
				</div>

				<div class={['extras', { more }]}>
					<select
						class="choice"
						aria-label="Speed"
						title="Speed"
						value={player.rate}
						onchange={(e) => player.setRate(Number(e.currentTarget.value))}
					>
						{#each RATES as rate (rate)}<option value={rate}>{rate}×</option>{/each}
					</select>
					<span class="relative flex items-center">
						<Moon size={16} class="pointer-events-none absolute left-2.5" aria-hidden="true" />
						<select
							class="choice pl-8"
							aria-label="Sleep timer"
							title="Sleep timer"
							value={sleepValue}
							onchange={(e) => setSleep(e.currentTarget.value)}
						>
							<option value="">Off</option>
							{#if sleepMinutes}<option value="timed">{sleepMinutes} min</option>{/if}
							{#if player.chapters.length > 1}<option value="chapter">Chapter</option>{/if}
							{#each [10, 15, 30, 45, 60, 90] as minutes (minutes)}
								{#if minutes !== sleepMinutes}<option value={minutes}>{minutes} min</option>{/if}
							{/each}
						</select>
					</span>
					{#if player.chapters.length > 1}
						<button class="icon" popovertarget="chapters" aria-label="Chapters" title="Chapters">
							<List size={20} />
						</button>
					{/if}
					<a
						class="icon relative"
						href="/queue"
						aria-label={waiting ? `Play queue, ${waiting} waiting` : 'Play queue'}
						title="Play queue"
					>
						<ListOrdered size={20} />
						{#if waiting}<span class="count" aria-hidden="true">{waiting}</span>{/if}
					</a>
					{#key player.edition?.id}
						{#if player.edition}<Bookmarks edition={player.edition.id} />{/if}
					{/key}
					<label class="volume">
						<Volume2 size={18} class="shrink-0 text-soft" aria-hidden="true" />
						<input
							type="range"
							class="slider"
							min="0"
							max="1"
							step="0.05"
							value={player.volume}
							aria-label="Volume"
							oninput={(e) => player.setVolume(e.currentTarget.valueAsNumber)}
						/>
					</label>
					<button class="icon" onclick={close} aria-label="Close player" title="Close player">
						<X size={20} />
					</button>
				</div>
			</div>

			<div
				id="chapters"
				popover
				class="panel chapters"
				bind:this={list}
				ontoggle={() => list?.querySelector('[aria-current]')?.scrollIntoView({ block: 'center' })}
			>
				<h2 class="px-3 pt-1 pb-2 font-semibold">Chapters</h2>
				<ol>
					{#each player.chapters as chapter, i (i)}
						<li>
							<button
								class="chapter"
								aria-current={i === player.chapterIndex ? 'true' : undefined}
								onclick={() => {
									player.seek(chapter.start_ms);
									list?.hidePopover();
								}}
							>
								<span>{chapter.title}</span>
								<span class="tabular-nums">{timestamp(chapter.start_ms)}</span>
							</button>
						</li>
					{/each}
				</ol>
			</div>
		{/if}
	</section>
{/if}

<style>
	.player {
		position: fixed;
		z-index: 11;
		/* Above the tabs on a phone. */
		inset: auto 0.5rem calc(4.25rem + env(safe-area-inset-bottom));
		padding: 0.5rem 0.75rem;
		box-shadow: 0 8px 30px rgb(0 0 0 / 0.4);
	}
	.screen {
		position: fixed;
		z-index: 11;
		right: 0.5rem;
		bottom: calc(4.75rem + env(safe-area-inset-bottom) + var(--player));
		width: min(24rem, calc(100% - 1rem));
		padding: 0.375rem;
		box-shadow: 0 8px 30px rgb(0 0 0 / 0.4);
	}
	.picture {
		margin-top: 0.375rem;
		cursor: pointer;
	}
	.picture :global(video) {
		display: block;
		width: 100%;
		max-height: 40dvh;
		border-radius: 0.5rem;
		background: black;
	}
	.screen.away,
	.picture.away {
		display: none;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		align-items: center;
		gap: 0 0.5rem;
	}
	.slider {
		min-width: 0;
		flex: 1;
		height: 1.75rem;
		accent-color: var(--accent);
	}
	.icon,
	.play {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		flex: none;
		place-items: center;
		border-radius: 999px;
	}
	.icon {
		color: var(--soft);
	}
	.icon:hover {
		background: var(--raised);
		color: var(--ink);
	}
	.play {
		margin: 0 0.25rem;
		background: var(--accent);
		color: var(--on-accent);
	}
	.wide,
	.volume {
		display: none;
	}
	.extras {
		display: none;
		grid-column: 1 / -1;
		align-items: center;
		justify-content: space-between;
		gap: 0.25rem;
		padding-top: 0.25rem;
	}
	.extras.more {
		display: flex;
		/* The narrowest phones take two lines. */
		flex-wrap: wrap;
	}
	.count {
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
	.choice {
		min-height: 2.5rem;
		border: 1px solid var(--line);
		border-radius: 0.5rem;
		background: var(--raised);
		padding-inline: 0.5rem;
		font-size: 0.875rem;
	}
	.choice.pl-8 {
		padding-left: 2rem;
	}
	.chapters {
		position: fixed;
		inset: auto 0.5rem 0.5rem auto;
		width: min(26rem, calc(100% - 1rem));
		max-height: min(32rem, 70dvh);
		margin: 0;
		overflow-y: auto;
		padding: 0.5rem;
		color: var(--ink);
		box-shadow: 0 8px 30px rgb(0 0 0 / 0.4);
	}
	.chapter {
		display: flex;
		width: 100%;
		justify-content: space-between;
		gap: 1rem;
		border-radius: 0.5rem;
		padding: 0.625rem 0.75rem;
		text-align: left;
	}
	.chapter:hover {
		background: var(--raised);
	}
	.chapter[aria-current] {
		color: var(--accent);
		font-weight: 600;
	}
	@media (min-width: 48rem) {
		.player {
			bottom: 0.5rem;
		}
		.screen {
			bottom: calc(1rem + var(--player));
		}
	}
	@media (min-width: 64rem) {
		.row {
			grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
		}
		.wide {
			display: grid;
		}
		.narrow {
			display: none;
		}
		.extras {
			display: flex;
			grid-column: auto;
			justify-content: flex-end;
			padding: 0;
		}
		.volume {
			display: flex;
			width: 8rem;
			align-items: center;
			gap: 0.375rem;
		}
	}
</style>
