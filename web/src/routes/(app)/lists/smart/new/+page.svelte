<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import SmartForm, { type Draft } from '#lib/components/SmartForm.svelte';

	let { data } = $props();

	async function create(body: Draft) {
		const made = await ok(api.POST('/api/v1/smart-collections', { body }));
		await goto(`/lists/smart/${made.id}`);
	}
</script>

<svelte:head><title>New smart collection – {instance.name}</title></svelte:head>
<h1 class="title-page">New smart collection</h1>
<p class="mt-1 mb-6 max-w-lg text-soft">
	It holds whatever matches its rules at the moment you look, so there is nothing to keep up to
	date.
</p>
{#if data.libraries.length === 0}
	<p>There is no library to make it in yet.</p>
{:else}
	<SmartForm libraries={data.libraries} onsave={create} oncancel={() => goto('/lists')} />
{/if}
