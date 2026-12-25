<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick } from 'svelte';
	import { ArrowDown, ArrowUp, Play, X } from '@lucide/svelte';
	import { player } from '#lib/player.svelte.ts';
	import { preferences } from '#lib/preferences.svelte.ts';
	import { queue, type QueueItem } from '#lib/queue.svelte.ts';

	const playing = $derived(player.episode?.episode.title ?? player.work?.title);

	let said = $state('');
	let heading = $state<HTMLHeadingElement>();

	function play(item: QueueItem) {
		if (item.kind === 'episode') void player.openEpisode(item.id);
		else void player.open(item.page, item.id);
	}

	async function move(item: QueueItem, index: number, by: 1 | -1) {
		queue.move(item.id, by);
		said = `${item.title} is now number ${index + by + 1}.`;
		// Keeps the keyboard on what moved.
		await tick();
		const button = (which: string) => document.getElementById(`${which}-${item.id}`);
		const same = button(by < 0 ? 'up' : 'down') as HTMLButtonElement | null;
		(same?.disabled ? button(by < 0 ? 'down' : 'up') : same)?.focus();
	}

	async function drop(item: QueueItem) {
		queue.remove(item.id);
		said = `${item.title} was taken off.`;
		await tick();
		heading?.focus();
	}

	async function clear() {
		queue.clear();
		said = 'The queue is empty.';
		await tick();
		heading?.focus();
	}
</script>

<svelte:head><title>Play queue – {instance.name}</title></svelte:head>

<div class="max-w-3xl">
	<h1 class="title-page outline-none" tabindex="-1" bind:this={heading}>Play queue</h1>
	<p class="mt-1 text-soft">
		What is here plays next, in this order, on this device. It comes before the rest of a list and
		before the next book of a series.
	</p>
	{#if playing}<p class="mt-3 break-words">Now in the player: {playing}</p>{/if}
	<p class="sr-only" role="status">{said}</p>

	{#if queue.items.length === 0}
		<p class="mt-8 text-soft">
			Nothing is waiting. Use “Add to queue” on an audiobook or a podcast episode.
		</p>
	{:else}
		<div class="mt-4 flex flex-wrap gap-3">
			<button class="button" onclick={clear}>Clear the queue</button>
		</div>
		<ol class="mt-4 border-t border-line" aria-label="Waiting">
			{#each queue.items as item, i (item.id)}
				<li class="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-line py-3">
					<a
						class="group min-w-40 flex-1"
						href="/{item.kind === 'episode' ? 'podcasts' : 'book'}/{item.page}"
					>
						<span class="block font-medium break-words group-hover:underline">{item.title}</span>
						<span class="block text-sm break-words text-soft">
							{item.kind === 'episode' ? 'Episode' : 'Audiobook'}{item.by ? `, ${item.by}` : ''}
						</span>
					</a>
					<div class="ml-auto flex">
						<button class="control" onclick={() => play(item)} aria-label="Play {item.title} now">
							<Play size={18} />
						</button>
						<button
							id="up-{item.id}"
							class="control"
							onclick={() => move(item, i, -1)}
							disabled={i === 0}
							aria-label="Move {item.title} up"
						>
							<ArrowUp size={18} />
						</button>
						<button
							id="down-{item.id}"
							class="control"
							onclick={() => move(item, i, 1)}
							disabled={i === queue.items.length - 1}
							aria-label="Move {item.title} down"
						>
							<ArrowDown size={18} />
						</button>
						<button class="control" onclick={() => drop(item)} aria-label="Remove {item.title}">
							<X size={18} />
						</button>
					</div>
				</li>
			{/each}
		</ol>
	{/if}

	<fieldset class="mt-8 border-t border-line pt-4">
		<legend class="title-section float-left mb-1 w-full">Playback on this device</legend>
		<label class="choice">
			<input
				type="checkbox"
				checked={preferences.series}
				onchange={(e) => preferences.setSeries(e.currentTarget.checked)}
			/>
			<span>
				Continue a series
				<span class="block text-sm text-soft">
					When an audiobook ends, the next one of its series is announced, then starts.
				</span>
			</span>
		</label>
		<label class="choice">
			<input
				type="checkbox"
				checked={preferences.rewind}
				onchange={(e) => preferences.setRewind(e.currentTarget.checked)}
			/>
			<span>
				Step back after a pause
				<span class="block text-sm text-soft">
					Resuming goes back 5 to 30 seconds, more after a longer break.
				</span>
			</span>
		</label>
	</fieldset>
</div>

<style>
	.control {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		place-items: center;
		border-radius: 0.5rem;
		color: var(--soft);
	}
	.control:hover:not(:disabled) {
		background: var(--raised);
		color: var(--ink);
	}
	.control:disabled {
		opacity: 0.35;
	}
	.choice {
		display: flex;
		clear: left;
		min-height: 2.75rem;
		cursor: pointer;
		align-items: flex-start;
		gap: 0.75rem;
		padding-block: 0.5rem;
	}
	.choice input {
		width: 1.25rem;
		height: 1.25rem;
		flex: none;
		accent-color: var(--accent);
	}
</style>
