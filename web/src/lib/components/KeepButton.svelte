<script lang="ts">
	/** Offers to keep a book or episode on this device, to use without a connection. */
	import { HardDriveDownload } from '@lucide/svelte';
	import { downloads, type Wanted } from '#lib/offline/downloads.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import KeptStatus from './KeptStatus.svelte';
	import Notice from './Notice.svelte';

	let { wanted, small = false }: { wanted: Wanted; small?: boolean } = $props();

	const item = $derived(downloads.find(wanted.id));
	/** Keeping a copy is taking one, so it needs the permission to download. */
	const allowed = $derived(downloads.supported && !session.offline && session.user?.can_download);
</script>

{#if item}
	<KeptStatus {item} />
{:else if allowed}
	<button class={['button', small && 'small']} onclick={() => downloads.keep(wanted)}>
		<HardDriveDownload size={small ? 14 : 16} aria-hidden="true" />Keep on this device
		{#if small}<span class="sr-only">{wanted.title}</span>{/if}
	</button>
	{#if downloads.error}<div class="mt-2"><Notice>{downloads.error}</Notice></div>{/if}
{/if}

<style>
	.small {
		min-height: 2.25rem;
		padding: 0.25rem 0.75rem;
		font-size: 0.875rem;
	}
</style>
