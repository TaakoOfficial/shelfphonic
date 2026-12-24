<script lang="ts">
	/** Adds a webhook, or changes one. */
	import { untrack } from 'svelte';
	import { events, type Event, type Webhook } from './events.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		/** Left out when adding one. */
		webhook?: Webhook;
		save: (values: { name: string; url: string; events: Event[] }) => Promise<unknown>;
		oncancel?: () => void;
	}
	let { webhook, save, oncancel }: Props = $props();

	// What is being edited starts from what is stored and is then the person's own.
	let name = $state(untrack(() => webhook?.name ?? ''));
	let url = $state('');
	let chosen = $state<Event[]>(untrack(() => [...(webhook?.events ?? [])]));
	const saving = new Task();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		const saved = await saving.run(async () => {
			if (chosen.length === 0) throw new Error('Choose at least one thing to be told about.');
			await save({ name, url, events: chosen });
		});
		if (saved && !webhook) {
			name = url = '';
			chosen = [];
		}
	}
</script>

<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={submit}>
	<Field label="Name" bind:value={name} maxlength={100} required />
	<Field
		label="Address"
		type="url"
		hint={webhook
			? 'Leave empty to keep the current address.'
			: 'Where to send, starting with https://. Plain http only reaches a network the server has been told to allow.'}
		bind:value={url}
		maxlength={2048}
		required={!webhook || !webhook.address}
	/>
	<fieldset class="flex flex-col gap-2">
		<legend class="mb-2 font-medium">Tell it when</legend>
		{#each events as { value, label } (value)}
			<label class="flex items-center gap-2">
				<input type="checkbox" bind:group={chosen} {value} />
				{label}
			</label>
		{/each}
	</fieldset>
	{#if saving.error}<Notice>{saving.error}</Notice>{/if}
	<div class="flex flex-wrap gap-3">
		<button class="button button-main" disabled={saving.busy}>
			{webhook ? 'Save' : 'Add webhook'}
		</button>
		{#if oncancel}
			<button class="button" type="button" onclick={oncancel}>Cancel</button>
		{/if}
	</div>
</form>
