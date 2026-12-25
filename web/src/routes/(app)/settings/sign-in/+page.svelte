<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	const saved = () => ({
		enabled: data.provider?.enabled ?? true,
		issuer: data.provider?.issuer ?? '',
		client_id: data.provider?.client_id ?? '',
		label: data.provider?.label ?? '',
		create_accounts: data.provider?.create_accounts ?? false,
		new_accounts_all_libraries: data.provider?.new_accounts_all_libraries ?? false
	});
	let form = $state(untrack(saved));
	let secret = $state('');
	/** For a client that the provider gave no secret. */
	let noSecret = $state(untrack(() => Boolean(data.provider) && !data.provider?.has_client_secret));
	const task = new Task();
	let confirm = $state<Confirm>();

	async function save(event: SubmitEvent) {
		event.preventDefault();
		const done = await task.run(async () => {
			const client_secret = noSecret ? '' : secret || null;
			await ok(api.PUT('/api/v1/oidc/provider', { body: { ...form, client_secret } }));
			await invalidateAll();
		}, 'Saved.');
		if (done) secret = '';
	}

	async function remove() {
		const removed = await task.run(async () => {
			await ok(api.DELETE('/api/v1/oidc/provider'));
			await invalidateAll();
		}, 'The provider is removed.');
		if (removed) {
			form = saved();
			secret = '';
			noSecret = false;
		}
	}
</script>

{#snippet option(
	label: string,
	key: 'enabled' | 'create_accounts' | 'new_accounts_all_libraries',
	hint = ''
)}
	<label class="flex min-h-9 items-start gap-3 py-1">
		<input type="checkbox" class="mt-0.5 size-5 shrink-0 accent-accent" bind:checked={form[key]} />
		<span>
			{label}{#if hint}<span class="block text-sm text-soft">{hint}</span>{/if}
		</span>
	</label>
{/snippet}

<svelte:head><title>Sign-in provider – {instance.name}</title></svelte:head>
<h1 class="title-page">Sign-in provider</h1>
<p class="mt-2 text-soft">
	Let people sign in through an OpenID Connect provider you run or trust. Password sign-in keeps
	working.
</p>

{#if !data.redirect_uri}
	<p class="panel mt-6 p-4">
		This needs the address people use to reach the server. Set
		<code class="break-all">SHELFPHONIC_PUBLIC_URL</code>, such as
		<code class="break-all">https://books.example.com</code>, and restart the server.
	</p>
{:else}
	<dl class="mt-6">
		<dt class="text-soft">Redirect URI, to enter at the provider</dt>
		<dd class="font-mono break-all select-all">{data.redirect_uri}</dd>
	</dl>

	<form class="mt-6 flex max-w-md flex-col gap-4" onsubmit={save}>
		<Field
			label="Issuer address"
			type="url"
			hint="As the provider shows it, without /.well-known. Addresses on your own network must be listed in SHELFPHONIC_OIDC_ALLOW."
			bind:value={form.issuer}
			autocomplete="off"
			autocapitalize="none"
			spellcheck="false"
			required
		/>
		<Field
			label="Client ID"
			bind:value={form.client_id}
			autocomplete="off"
			autocapitalize="none"
			spellcheck="false"
			required
		/>
		{#if !noSecret}
			<Field
				label="Client secret"
				type="password"
				hint={data.provider?.has_client_secret
					? 'Saved. Leave empty to keep it.'
					: 'Stored encrypted and never shown again.'}
				bind:value={secret}
				autocomplete="new-password"
				required={!data.provider?.has_client_secret}
			/>
		{/if}
		<label class="flex min-h-9 items-center gap-3">
			<input type="checkbox" class="size-5 accent-accent" bind:checked={noSecret} />
			The provider gave no client secret (a public client)
		</label>
		<Field
			label="Button label"
			hint="The sign-in page shows “Sign in with” and this name."
			bind:value={form.label}
			maxlength={60}
			required
		/>
		<fieldset>
			<legend class="mb-1 font-medium">Who may sign in</legend>
			{@render option('Offer this provider on the sign-in page', 'enabled')}
			{@render option(
				'Create accounts for new people',
				'create_accounts',
				'Anyone the provider signs in gets an ordinary account. Off, people need an account here first and link it themselves. Existing accounts are never taken over by a matching name or email address.'
			)}
			{#if form.create_accounts}
				{@render option(
					'New accounts see every library',
					'new_accounts_all_libraries',
					'Otherwise they see none until you choose under People.'
				)}
			{/if}
		</fieldset>
		<p class="text-sm text-soft">
			Accounts with two-step sign-in are still asked for their code. Roles and permissions are set
			here, under People, and nothing the provider says changes them. Turning an account off blocks
			it however it signs in.
		</p>
		{#if task.error}<Notice>{task.error}</Notice>{/if}
		{#if task.done}<Notice tone="done">{task.done}</Notice>{/if}
		<div class="flex flex-wrap gap-3">
			<button class="button button-main" disabled={task.busy}>Save</button>
			{#if data.provider}
				<button type="button" class="button button-danger" onclick={() => confirm?.open()}>
					Remove provider
				</button>
			{/if}
		</div>
	</form>

	<Confirm
		bind:this={confirm}
		title="Remove the sign-in provider?"
		body="Nobody can sign in with it any more. People who have no password need one set under People."
		action="Remove"
		onconfirm={remove}
	/>
{/if}
