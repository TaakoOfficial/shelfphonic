<script lang="ts">
	import { goto } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	let username = $state('');
	let password = $state('');
	let setupToken = $state('');
	const task = new Task();

	async function create(event: SubmitEvent) {
		event.preventDefault();
		const created = await task.run(async () => {
			const body = { username, password, setup_token: setupToken || null };
			await session.accept(await ok(api.POST('/api/v1/setup', { body })));
		});
		if (created) await goto('/settings/libraries');
	}
</script>

<Gate
	title="Set up your server"
	intro="Create the account that will manage it. Next, you'll add your books."
>
	<form class="flex flex-col gap-4" onsubmit={create}>
		<Field
			label="Username"
			bind:value={username}
			autocomplete="username"
			autocapitalize="none"
			required
		/>
		<Field
			label="Password"
			type="password"
			hint="At least 10 characters."
			bind:value={password}
			minlength={10}
			autocomplete="new-password"
			required
		/>
		{#if data.status.needs_setup_token}
			<Field
				label="Setup token"
				hint="The value of SHELFPHONIC_SETUP_TOKEN on the server."
				bind:value={setupToken}
				autocomplete="off"
				required
			/>
		{/if}
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		<button class="button button-main" disabled={task.busy}>Create account</button>
	</form>
</Gate>
