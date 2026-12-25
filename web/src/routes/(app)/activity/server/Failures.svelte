<script lang="ts">
	import type { Dashboard } from '#lib/api/client.ts';
	import { when } from '#lib/format.ts';

	let { failures, none }: { failures: Dashboard['stream_errors']; none: string } = $props();
</script>

{#if failures.length === 0}
	<p class="text-soft">{none}</p>
{:else}
	<ul>
		{#each failures.slice(0, 10) as failure, i (i)}
			<li class="border-b border-line py-2">
				<p class="break-all">
					<span class="font-medium tabular-nums">{failure.status}</span>
					{failure.code ?? ''}
				</p>
				<p class="text-sm break-all text-soft">
					{failure.method}
					{failure.route}, {when(failure.at)}
				</p>
			</li>
		{/each}
	</ul>
{/if}
