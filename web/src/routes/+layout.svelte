<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import Gate from '#lib/components/Gate.svelte';
	import { downloads } from '#lib/offline/downloads.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import '../app.css';
	let { data, children } = $props();

	/** A server that was down sends no event, so it is asked for now and then. */
	const RETRY_EVERY = 30_000;

	async function back() {
		if (data.unreachable) return location.reload();
		if (session.offline) await downloads.reconnected();
	}

	// However the server was found again, the pages need loading afresh.
	let wasOffline = false;
	$effect(() => {
		if (wasOffline && !session.offline && session.user) void invalidateAll();
		wasOffline = session.offline;
	});

	$effect(() => {
		if (!session.offline) return;
		const timer = setInterval(() => void back(), RETRY_EVERY);
		return () => clearInterval(timer);
	});
</script>

<svelte:window ononline={back} />

{#if data.unreachable}
	<Gate
		title="Can't reach your server"
		intro="Check your connection, and that the server is running. This page tries again when your connection returns."
	>
		<button class="button button-main" onclick={() => location.reload()}>Try again</button>
	</Gate>
{:else}
	{@render children()}
{/if}
