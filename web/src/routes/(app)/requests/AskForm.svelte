<script lang="ts">
	import { api, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		/** What to start the title with, such as a search that found nothing. */
		start: string;
		onasked: () => Promise<unknown>;
	}
	let { start, onasked }: Props = $props();

	// Follows what it was started with until something else is typed.
	let title = $derived(start);
	let author = $state('');
	let kind = $state<'ebook' | 'audiobook'>('ebook');
	let note = $state('');
	const task = new Task();

	async function ask(event: SubmitEvent) {
		event.preventDefault();
		const form = event.currentTarget as HTMLFormElement;
		const body = { title, author, kind, note };
		const asked = await task.run(
			() => ok(api.POST('/api/v1/requests', { body })),
			`Asked for “${title.trim()}”.`
		);
		if (!asked) return;
		title = author = note = '';
		form.querySelector('input')?.focus();
		await onasked();
	}
</script>

<form class="mt-4 flex max-w-2xl flex-col gap-4" aria-label="Ask for a book" onsubmit={ask}>
	<div class="grid gap-4 sm:grid-cols-2">
		<Field label="Title" bind:value={title} required maxlength={200} autocomplete="off" />
		<Field label="Author" bind:value={author} required maxlength={200} autocomplete="off" />
	</div>
	<fieldset>
		<legend class="font-medium">Format</legend>
		<div class="mt-1 flex flex-wrap gap-x-6">
			<label class="flex min-h-11 items-center gap-2">
				<input type="radio" value="ebook" bind:group={kind} /> Ebook
			</label>
			<label class="flex min-h-11 items-center gap-2">
				<input type="radio" value="audiobook" bind:group={kind} /> Audiobook
			</label>
		</div>
	</fieldset>
	<div class="flex flex-col gap-1.5">
		<label for="request-note" class="font-medium">Note (optional)</label>
		<textarea
			id="request-note"
			class="field"
			rows="2"
			maxlength="1000"
			aria-describedby="request-note-hint"
			bind:value={note}></textarea>
		<p id="request-note-hint" class="text-sm text-soft">
			Such as an edition or a narrator. Administrators see it with your name.
		</p>
	</div>
	{#if task.error}<Notice>{task.error}</Notice>{/if}
	{#if task.done}<Notice tone="done">{task.done}</Notice>{/if}
	<div><button class="button button-main" disabled={task.busy}>Ask for it</button></div>
</form>
