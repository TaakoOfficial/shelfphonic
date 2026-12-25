<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { replaceState } from '$app/navigation';
	import { api, ApiError, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let token = $state<string>();
	let password = $state('');
	let again = $state('');
	let code = $state('');
	let needsCode = $state(false);
	let codeBox = $state<HTMLDivElement>();
	let changed = $state(false);
	const task = new Task();

	// The token is after `#`, which is never sent to a server. It is taken out of the address
	// bar and the history once read.
	onMount(async () => {
		token = location.hash.slice(1);
		if (!token) return;
		await tick();
		replaceState(location.pathname, {});
	});

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		let asked = false;
		const done = await task.run(async () => {
			if (password !== again) throw new Error("The two passwords don't match.");
			const body = { token: token ?? '', new_password: password, code: needsCode ? code : null };
			try {
				await ok(api.POST('/api/v1/auth/recovery/reset', { body }));
			} catch (error) {
				if (!(error instanceof ApiError && error.code === 'code_needed')) throw error;
				asked = true;
			}
		});
		if (asked) {
			needsCode = true;
			await tick();
			codeBox?.querySelector('input')?.focus();
		} else if (done) changed = true;
	}
</script>

<Gate title="Choose a new password">
	{#if changed}
		<Notice tone="done">
			Your password has been changed, and you are signed out everywhere. Sign in with the new one.
		</Notice>
		<a class="button button-main text-center" href="/login" data-sveltekit-reload>Sign in</a>
	{:else if token === ''}
		<p>This page is opened from the link in the email.</p>
		<a class="link self-center" href="/recover" data-sveltekit-reload>Ask for a link</a>
	{:else}
		<form class="flex flex-col gap-4" onsubmit={submit}>
			<Field
				label="New password"
				type="password"
				hint="At least 10 characters."
				bind:value={password}
				autocomplete="new-password"
				minlength={10}
				required
			/>
			<Field
				label="New password again"
				type="password"
				bind:value={again}
				autocomplete="new-password"
				required
			/>
			{#if needsCode}
				<div bind:this={codeBox}>
					<Field
						label="Code"
						hint="This account uses two-step sign-in. From your authenticator app, or a recovery code."
						bind:value={code}
						autocomplete="one-time-code"
						autocapitalize="none"
						spellcheck="false"
						required
					/>
				</div>
			{/if}
			{#if task.error}<Notice>{task.error}</Notice>{/if}
			<button class="button button-main" disabled={task.busy}>Set password</button>
		</form>
	{/if}
</Gate>
