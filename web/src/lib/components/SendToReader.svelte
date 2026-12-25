<script lang="ts">
	/** Sends a book to one of the person's e-readers by email, where the server can. */
	import { onMount } from 'svelte';
	import { Send } from '@lucide/svelte';
	import { api, ok, type Edition } from '#lib/api/client.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { edition }: { edition: Edition } = $props();
	const id = $props.id();

	const sendable = ['epub', 'kepub', 'pdf', 'mobi', 'azw3', 'fb2', 'fbz', 'cbz', 'cbr', 'cb7'];
	let readers = $state<components['schemas']['Ereaders']>();
	let chosen = $state('');
	const task = new Task();

	// Asked for here and not by the page, so that a book opens without a connection too.
	onMount(async () => {
		readers = await ok(api.GET('/api/v1/ereaders')).catch(() => undefined);
		chosen = readers?.devices[0]?.id ?? '';
	});

	function send(event: SubmitEvent) {
		event.preventDefault();
		const reader = readers?.devices.find((device) => device.id === chosen);
		if (!reader) return;
		void task.run(
			() =>
				ok(
					api.POST('/api/v1/ereaders/{id}/send', {
						params: { path: { id: reader.id } },
						body: { edition_id: edition.id }
					})
				),
			`Queued for ${reader.name}. Email and e-readers, in settings, shows how it went.`
		);
	}
</script>

{#if readers?.available && sendable.includes(edition.files[0]?.format ?? '')}
	{#if readers.devices.length === 0}
		<p class="mt-4">
			<a class="link" href="/settings/email">Add an e-reader</a> to send this book to it by email.
		</p>
	{:else}
		<form class="mt-4 flex max-w-md flex-wrap items-end gap-3" onsubmit={send}>
			{#if readers.devices.length > 1}
				<div class="flex min-w-0 grow flex-col gap-1.5">
					<label for={id} class="font-medium">E-reader</label>
					<select {id} class="field" bind:value={chosen}>
						{#each readers.devices as device (device.id)}
							<option value={device.id}>{device.name}</option>
						{/each}
					</select>
				</div>
			{/if}
			<button class="button" disabled={task.busy}>
				<Send size={16} aria-hidden="true" />
				{readers.devices.length > 1 ? 'Send by email' : `Send to ${readers.devices[0]?.name}`}
			</button>
		</form>
		{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
		{#if task.done}<div class="mt-3"><Notice tone="done">{task.done}</Notice></div>{/if}
	{/if}
{/if}
