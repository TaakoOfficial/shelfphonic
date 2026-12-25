<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { tick } from 'svelte';
	import { api, ApiError, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { supported, usePasskey } from '#lib/passkeys.ts';
	import { session } from '#lib/session.svelte.ts';
	import { problemWith } from '#lib/sso.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	/** Set when coming back from the sign-in provider. */
	const result = page.url.searchParams.get('sso');
	/** The provider is done; the account's two-step code is still wanted. */
	let providerCode = $state(result === 'code');

	// Browsers only offer a passkey on the address it was made for.
	const passkeys = $derived(data.methods?.passkey_origin === location.origin && supported());
	const provider = $derived(data.methods?.provider);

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

	async function withPasskey() {
		const signedIn = await task.run(async () => {
			const { ceremony, options } = await ok(api.POST('/api/v1/auth/passkey-sign-in/start'));
			const body = { ceremony, credential: await usePasskey(options) };
			await session.accept(await ok(api.POST('/api/v1/auth/passkey-sign-in/finish', { body })));
		});
		if (signedIn) await goto(destination());
	}

	async function sendCode(event: SubmitEvent) {
		event.preventDefault();
		const signedIn = await task.run(async () => {
			try {
				await session.accept(await ok(api.POST('/api/v1/auth/oidc/code', { body: { code } })));
			} catch (error) {
				// Nothing left to add the code to.
				if (error instanceof ApiError && error.code === 'ceremony_expired') providerCode = false;
				throw error;
			}
		});
		if (signedIn) await goto(destination());
	}

	async function signIn(event: SubmitEvent) {
		event.preventDefault();
		let asked = false;
		const signedIn = await task.run(async () => {
			const body = { username, password, code: needsCode ? code : null };
			try {
				await session.accept(await ok(api.POST('/api/v1/auth/login', { body })));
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
	{#if providerCode}
		<form class="flex flex-col gap-4" onsubmit={sendCode}>
			<p class="text-soft">
				This account uses two-step sign-in, so it asks for a code here as well as your sign-in
				provider.
			</p>
			<Field
				label="Code"
				hint="From your authenticator app, or a recovery code."
				bind:value={code}
				autocomplete="one-time-code"
				autocapitalize="none"
				spellcheck="false"
				required
			/>
			{#if task.error}<Notice>{task.error}</Notice>{/if}
			<button class="button button-main" disabled={task.busy}>Sign in</button>
			<a class="link self-center" href="/login" data-sveltekit-reload>Start again</a>
		</form>
	{:else}
		<form class="flex flex-col gap-4" onsubmit={signIn}>
			{#if problemWith(result) && !task.error}<Notice>{problemWith(result)}</Notice>{/if}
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
			{#if data.methods?.password_reset}
				<a class="link self-center" href="/recover">Forgot your password?</a>
			{/if}
		</form>
		{#if passkeys || provider}
			<div class="mt-6 flex flex-col gap-3 border-t border-line pt-6">
				{#if passkeys}
					<button type="button" class="button" onclick={withPasskey} disabled={task.busy}>
						Sign in with a passkey
					</button>
				{/if}
				{#if provider}
					<!-- A page load: the server sends the browser on to the provider. -->
					<a
						class="button text-center"
						href="{provider.start_url}?next={encodeURIComponent(destination())}"
						data-sveltekit-reload
						rel="external"
					>
						Sign in with {provider.label}
					</a>
				{/if}
			</div>
		{/if}
	{/if}
</Gate>
