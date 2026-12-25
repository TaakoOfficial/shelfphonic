<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { page } from '$app/state';
	import { session } from '#lib/session.svelte.ts';
</script>

<svelte:head><title>Problem – {instance.name}</title></svelte:head>
<main class="mx-auto max-w-lg px-5 py-24">
	<h1 class="title-page">{page.status === 404 ? 'Nothing here' : "This page didn't load"}</h1>
	<p class="mt-3 text-soft">{page.error?.message}</p>
	<div class="mt-6 flex gap-3">
		<button class="button button-main" onclick={() => location.reload()}>Try again</button>
		<a class="button" href="/">Go home</a>
		{#if session.user}<a class="button" href="/downloads">On this device</a>{/if}
	</div>
</main>
