<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { tick } from 'svelte';
	import { api, ApiError, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let username = $state('');
	let password = $state('');
	const task = new Task();
	/** Asked for once the password is right, on accounts with two-step sign-in. */
	let needsCode = $state(false);
	let code = $state('');
	let codeBox = $state<HTMLDivElement>();

	/** Only ever leads to a page on this server. */
	function destination(): string {
		const next = new URL(page.url.searchParams.get('next') ?? '/', page.url.origin);
		return next.origin === page.url.origin ? next.pathname + next.search : '/';
	}

	async function signIn(event: SubmitEvent) {
		event.preventDefault();
		let asked = false;
		const signedIn = await task.run(async () => {
			const body = { username, password, code: needsCode ? code : null };
			try {
				session.accept(await ok(api.POST('/api/v1/auth/login', { body })));
			} catch (error) {
				if (!(error instanceof ApiError && error.code === 'code_required')) throw error;
				asked = true;
			}
		});
		if (asked) {
			needsCode = true;
			await tick();
			codeBox?.querySelector('input')?.focus();
		} else if (signedIn) await goto(destination());
	}
</script>

<Gate title="Sign in">
	<form class="flex flex-col gap-4" onsubmit={signIn}>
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
			bind:value={password}
			autocomplete="current-password"
			required
		/>
		{#if needsCode}
			<div bind:this={codeBox}>
				<Field
					label="Code"
					hint="From your authenticator app, or a recovery code."
					bind:value={code}
					autocomplete="one-time-code"
					autocapitalize="none"
					spellcheck="false"
					required
				/>
			</div>
		{/if}
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		<button class="button button-main" disabled={task.busy}>Sign in</button>
	</form>
</Gate>
