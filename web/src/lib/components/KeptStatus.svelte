<script lang="ts">
	/** How far a copy kept on this device has got, and what can be done about it. */
	import { CircleCheck, Pause, Play, Trash2, X } from '@lucide/svelte';
	import { bytes } from '#lib/format.ts';
	import { downloads } from '#lib/offline/downloads.svelte.ts';
	import type { Item } from '#lib/offline/store.ts';

	let { item }: { item: Item } = $props();

	const share = $derived(
		item.size ? item.got / item.size : item.parts ? item.done / item.parts : 0
	);
	const percent = $derived(Math.min(Math.round(share * 100), 100));
	const amount = $derived(
		item.size ? `${bytes(item.got)} of ${bytes(item.size)}` : `${bytes(item.got)} so far`
	);
</script>

<div class="flex flex-col gap-2">
	{#if item.state === 'done'}
		<div class="flex flex-wrap items-center gap-x-3 gap-y-2">
			<span class="inline-flex items-center gap-1.5 text-sm text-soft">
				<CircleCheck size={16} aria-hidden="true" />Kept on this device, {bytes(item.got)}
			</span>
			<button class="button small" onclick={() => downloads.remove(item.id)}>
				<Trash2 size={14} aria-hidden="true" />Remove from this device
				<span class="sr-only">{item.title}</span>
			</button>
		</div>
	{:else}
		<div class="max-w-md">
			<div
				class="progress-line"
				role="progressbar"
				aria-label="Keeping {item.title} on this device"
				aria-valuemin="0"
				aria-valuemax="100"
				aria-valuenow={percent}
			>
				<span style:width="{percent}%"></span>
			</div>
			<p class="mt-1.5 text-sm text-soft tabular-nums">
				{item.state === 'downloading' ? 'Downloading' : 'Stopped'} at {percent}%, {amount}
			</p>
		</div>
		{#if item.error}
			<p class={['text-sm', item.state === 'failed' ? 'text-danger' : 'text-warn']} role="alert">
				{item.error}
			</p>
		{/if}
		<div class="flex flex-wrap gap-2">
			{#if item.state === 'downloading'}
				<button class="button small" onclick={() => downloads.pause(item.id)}>
					<Pause size={14} aria-hidden="true" />Pause
					<span class="sr-only">downloading {item.title}</span>
				</button>
			{:else}
				<button class="button small" onclick={() => downloads.resume(item.id)}>
					<Play size={14} aria-hidden="true" />Resume
					<span class="sr-only">downloading {item.title}</span>
				</button>
			{/if}
			<button class="button small" onclick={() => downloads.remove(item.id)}>
				<X size={14} aria-hidden="true" />Cancel
				<span class="sr-only">downloading {item.title}</span>
			</button>
		</div>
	{/if}
</div>

<style>
	.small {
		min-height: 2.25rem;
		padding: 0.25rem 0.75rem;
		font-size: 0.875rem;
	}
</style>
