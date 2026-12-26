<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { Pause, Play, SkipBack, SkipForward, X } from '@lucide/svelte';
	import { api, messageOf, ok, type Book } from '#lib/api/client.ts';
	import { player, RATES } from '#lib/player.svelte.ts';
	import { Narrator, type Stage } from '#lib/reader/narrator.svelte.ts';
	import type { Place } from '#lib/reader/position.ts';
	import { session } from '#lib/session.svelte.ts';

	interface Props {
		book: Book;
		edition: string;
		title: string;
		stage: () => Stage | null;
		onmove: (place: Place) => void;
		onclose: () => void;
	}
	let { book, edition, title, stage, onmove, onclose }: Props = $props();

	const sound = new Audio();
	sound.preload = 'auto';
	const params = () => ({ path: { id: edition } });

	// svelte-ignore state_referenced_locally
	const narrator = new Narrator({
		chapters: book.chapters,
		async clips(chapter) {
			const path = book.chapters[chapter]!.path;
			const found = await ok(
				api.GET('/api/v1/editions/{id}/book/narration', {
					params: { ...params(), query: { path } }
				})
			);
			return found.clips;
		},
		address: (path) => `/api/v1/editions/${edition}/book/audio?${new URLSearchParams({ path })}`,
		stage: () => stage(),
		save: (place) => onmove(place),
		async hold(playing) {
			try {
				if (playing === null) {
					await ok(api.DELETE('/api/v1/streams/{id}', { params: params(), keepalive: true }));
				} else {
					await ok(api.PUT('/api/v1/streams/{id}', { params: params(), body: { playing } }));
				}
			} catch (error) {
				// Only a full account stops the voice; being offline is no reason to.
				if (error instanceof Error && 'code' in error && error.code === 'stream_limit') throw error;
			}
		},
		async explain(path) {
			await session.refresh();
			try {
				await ok(
					api.GET('/api/v1/editions/{id}/book/audio', {
						params: { ...params(), query: { path } },
						headers: { range: 'bytes=0-0' },
						parseAs: 'blob'
					})
				);
			} catch (error) {
				return error instanceof TypeError
					? "The narration couldn't be loaded. Check your connection."
					: messageOf(error);
			}
			return "This browser can't play this recording.";
		},
		rate: () => player.rate,
		sound
	});

	/** Called when another chapter is on screen. */
	export const shown = () => void narrator.offer();
	export const wandered = () => narrator.wandered();
	export const playFrom = (chapter: number, anchor: string) => {
		player.pause();
		void narrator.playFrom(chapter, anchor);
	};

	function toggle() {
		// One voice at a time.
		if (!narrator.playing) player.pause();
		narrator.toggle();
	}

	$effect(() => {
		if (player.playing) untrack(() => narrator.pause());
	});

	/** Headset and lock screen buttons, while this is what is being heard. */
	function takeKeys() {
		if (!('mediaSession' in navigator)) return;
		navigator.mediaSession.metadata = new MediaMetadata({ title });
		// A time in the audiobook means nothing here.
		navigator.mediaSession.setActionHandler('seekto', null);
		const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
			['play', () => void narrator.play()],
			['pause', () => narrator.pause()],
			['stop', () => onclose()],
			['seekbackward', () => narrator.previous()],
			['seekforward', () => narrator.next()],
			['previoustrack', () => narrator.previous()],
			['nexttrack', () => narrator.next()]
		];
		for (const [action, handler] of actions) {
			try {
				navigator.mediaSession.setActionHandler(action, handler);
			} catch {
				/* this browser does not know the action */
			}
		}
	}

	$effect(() => {
		if (narrator.playing) untrack(takeKeys);
	});

	// Speed is one choice for everything that is heard.
	$effect(() => {
		void player.rate;
		untrack(() => narrator.paced());
	});

	onMount(() => {
		// Fine enough to stop between sentences; `timeupdate` alone is not, but it goes on in a
		// hidden tab, where frames don't.
		let frame = 0;
		const watch = () => {
			narrator.tick();
			frame = requestAnimationFrame(watch);
		};
		watch();
		const leaving = () => narrator.pause();
		window.addEventListener('pagehide', leaving);
		void narrator.offer();
		return () => {
			cancelAnimationFrame(frame);
			window.removeEventListener('pagehide', leaving);
			narrator.close();
			player.takeMediaKeys();
		};
	});
</script>

<section class="border-t border-line bg-panel px-1 py-1" aria-label="Read along">
	{#if narrator.error}
		<p class="px-2 pb-1 text-danger" role="alert">{narrator.error}</p>
	{/if}
	<p class="px-2 text-center text-sm text-soft" role="status">{narrator.note}</p>
	{#if !narrator.following}
		<div class="pb-1 text-center">
			<button class="button small" onclick={() => narrator.back()}>Back to the narration</button>
		</div>
	{/if}
	<div class="flex flex-wrap items-center gap-1">
		<button class="tool" onclick={() => narrator.previous()} aria-label="Previous sentence">
			<SkipBack size={20} />
		</button>
		<button class="tool" onclick={toggle} aria-label={narrator.playing ? 'Pause' : 'Play'}>
			{#if narrator.playing}
				<Pause size={22} fill="currentColor" />
			{:else}
				<Play size={22} fill="currentColor" />
			{/if}
		</button>
		<button class="tool" onclick={() => narrator.next()} aria-label="Next sentence">
			<SkipForward size={20} />
		</button>
		<input
			type="range"
			class="min-w-24 flex-1 accent-accent"
			aria-label="Sentence in this section"
			aria-valuetext="Sentence {narrator.index + 1} of {narrator.clips.length}"
			min="0"
			max={Math.max(narrator.clips.length - 1, 0)}
			value={narrator.index}
			disabled={!narrator.clips.length}
			onchange={(event) => narrator.seek(event.currentTarget.valueAsNumber)}
		/>
		<select
			class="min-h-11 rounded-lg border border-line bg-raised px-2 text-sm"
			aria-label="Speed"
			value={player.rate}
			onchange={(event) => player.setRate(Number(event.currentTarget.value))}
		>
			{#each RATES as rate (rate)}<option value={rate}>{rate}×</option>{/each}
		</select>
		<button class="tool" onclick={onclose} aria-label="Stop reading along">
			<X size={20} />
		</button>
	</div>
</section>
