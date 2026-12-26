<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { bounces }: { bounces: components['schemas']['Bounce'][] } = $props();

	const clearing = new Task();
	function clear(address: string) {
		void clearing.run(async () => {
			await ok(api.POST('/api/v1/email/bounces/clear', { body: { address } }));
			await invalidateAll();
		}, `${address} is cleared.`);
	}
</script>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Addresses that bounced</h2>
	<p class="mt-2 text-soft">
		Nothing more is sent to an address that is marked as not working until it is cleared.
	</p>
	<div class="mt-3">
		{#if clearing.error}<Notice>{clearing.error}</Notice>{/if}
		{#if clearing.done}<Notice tone="done">{clearing.done}</Notice>{/if}
	</div>
	{#if bounces.length === 0}
		<p class="mt-2">None.</p>
	{:else}
		<ul class="mt-2" aria-label="Addresses that bounced">
			{#each bounces as bounce (bounce.address)}
				<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
					<span class="min-w-0">
						<span class="font-semibold break-all">{bounce.address}</span>
						<span class={['block text-sm', bounce.blocked ? 'text-warn' : 'text-soft']}>
							{bounce.blocked ? 'Not working: nothing is sent to it.' : 'Still sent to.'}
							{bounce.source === 'refused' ? 'Refused by the mail server' : 'Came back'}
							{when(bounce.last_at)}{bounce.times > 1 ? `, ${bounce.times} times in all` : ''}.
						</span>
						<span class="block text-sm break-words text-soft">
							{bounce.code ? `${bounce.code} ` : ''}{bounce.detail}
						</span>
					</span>
					<button
						class="button"
						aria-label="Clear {bounce.address}"
						onclick={() => clear(bounce.address)}
						disabled={clearing.busy}
					>
						Clear
					</button>
				</li>
			{/each}
		</ul>
	{/if}
</section>
