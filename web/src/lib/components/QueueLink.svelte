<script lang="ts">
	import { ListOrdered } from '@lucide/svelte';
	import { count } from '#lib/format.ts';
	import { queue } from '#lib/queue.svelte.ts';
</script>

<!-- On a phone this is the way to the queue while nothing is in the player. -->
{#if queue.items.length > 0}
	<p class="mb-4">
		<a class="button" href="/queue">
			<ListOrdered size={16} aria-hidden="true" />
			Play queue: {count(queue.items.length, 'item')} waiting
		</a>
	</p>
{/if}
