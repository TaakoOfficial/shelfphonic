<script lang="ts">
	/** Set by whoever hosts the server, and not changeable from here. */
	import type { components } from '#lib/api/schema.d.ts';
	import { instance } from '#lib/instance.svelte.ts';
	import { planFacts } from '#lib/plan.ts';
	import Facts from './Facts.svelte';

	let { plan }: { plan: components['schemas']['PlanReport'] } = $props();
</script>

<section class="mt-6" aria-labelledby="plan">
	<h2 id="plan" class="title-section mb-2">Plan limits</h2>
	<Facts facts={planFacts(plan)} />
	<p class="mt-2 text-sm text-soft">
		Set by whoever hosts this server.
		{#if instance.supportUrl}
			<a class="link underline" href={instance.supportUrl} rel="noreferrer">Contact support</a> to change
			them.
		{/if}
	</p>
</section>
