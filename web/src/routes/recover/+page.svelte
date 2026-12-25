<script lang="ts">
	import { api, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	let identifier = $state('');
	let asked = $state(false);
	const task = new Task();

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		asked = await task.run(() => ok(api.POST('/api/v1/auth/recovery', { body: { identifier } })));
	}
</script>

<Gate title="Forgot your password?">
	{#if !data.available}
		<p>This server can't reset passwords by email. Ask its administrator.</p>
	{:else if asked}
		<Notice tone="done">
			If an account with a confirmed email address matches, a link is on its way there. It works
			once, for 30 minutes.
		</Notice>
	{:else}
		<form class="flex flex-col gap-4" onsubmit={submit}>
			<Field
				label="Username or email address"
				bind:value={identifier}
				autocomplete="username"
				autocapitalize="none"
				maxlength={254}
				required
			/>
			{#if task.error}<Notice>{task.error}</Notice>{/if}
			<button class="button button-main" disabled={task.busy}>Send a link</button>
		</form>
	{/if}
	<a class="link self-center" href="/login">Back to sign in</a>
</Gate>
