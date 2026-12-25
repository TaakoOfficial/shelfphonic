<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import Proof from '../Proof.svelte';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	const address = `${location.origin}/api/v1`;

	let name = $state('');
	let readOnly = $state(true);
	let days = $state('90');
	let password = $state('');
	let code = $state('');
	let made = $state<{ id: string; name: string; key: string }>();
	let madeHeading = $state<HTMLHeadingElement>();
	const creating = new Task();

	async function create(event: SubmitEvent) {
		event.preventDefault();
		const created = await creating.run(async () => {
			made = await ok(
				api.POST('/api/v1/auth/api-keys', {
					body: {
						name,
						read_only: readOnly,
						expires_in_days: days ? Number(days) : undefined,
						current_password: password,
						code: code || undefined
					}
				})
			);
			await invalidateAll();
		});
		// A code works once, so it is never kept for another try.
		code = '';
		if (!created) return;
		name = password = '';
		copying.done = copying.error = '';
		await tick();
		madeHeading?.focus();
	}

	const copying = new Task();
	// The clipboard is only there over HTTPS or on the computer running the server.
	const canCopy = Boolean(navigator.clipboard);
	const copy = () =>
		copying.run(() => navigator.clipboard.writeText(made?.key ?? ''), 'Key copied.');

	const revoking = new Task();
	let chosen = $state<{ id: string; name: string }>();
	let confirm: Confirm;
	async function ask(item: { id: string; name: string }) {
		chosen = item;
		await tick();
		confirm.open();
	}
	const revoke = () => {
		const item = chosen;
		if (!item) return;
		return revoking.run(async () => {
			await ok(api.DELETE('/api/v1/auth/api-keys/{id}', { params: { path: { id: item.id } } }));
			if (made?.id === item.id) made = undefined;
			await invalidateAll();
		}, `${item.name} no longer works.`);
	};

	const expired = (at: number | null | undefined) => at != null && at <= Date.now();
</script>

<svelte:head><title>API keys – {instance.name}</title></svelte:head>
<h1 class="title-page">API keys</h1>
<p class="mt-2 text-soft">
	A key lets a script use this server as you, without your password. It can reach your libraries,
	books, lists and requests, never more than your account can, and can't change accounts, passwords
	or ways of signing in.
</p>
<p class="mt-3">
	Send it as <code class="break-all">Authorization: Bearer &lt;key&gt;</code> to addresses under
	<span class="font-mono break-all">{address}</span>.
</p>

<section class="mt-8 border-t border-line pt-6">
	<h2 class="title-section">New key</h2>
	<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={create}>
		<Field
			label="Name"
			hint="What will use it, such as the name of the script."
			bind:value={name}
			maxlength={100}
			required
		/>
		<label class="flex items-center gap-2">
			<input type="checkbox" bind:checked={readOnly} />
			Read only
		</label>
		<div class="flex flex-col gap-1.5">
			<label for="expiry" class="font-medium">Expires</label>
			<select id="expiry" class="field" bind:value={days}>
				<option value="30">In 30 days</option>
				<option value="90">In 90 days</option>
				<option value="365">In a year</option>
				<option value="">Never</option>
			</select>
		</div>
		<Proof
			hasPassword={data.account.has_password}
			twoFactor={data.twoFactor.enabled}
			bind:password
			bind:code
		/>
		{#if creating.error}<Notice>{creating.error}</Notice>{/if}
		<button class="button button-main self-start" disabled={creating.busy}>Create key</button>
	</form>

	{#if made}
		<div class="panel mt-6 p-4 sm:p-5">
			<h3 class="font-semibold break-words" tabindex="-1" bind:this={madeHeading}>
				Key for {made.name}
			</h3>
			<p class="mt-3 font-mono break-all">{made.key}</p>
			<p class="mt-2 text-sm text-soft">Copy it now. It won't be shown again.</p>
			<div class="mt-4 flex flex-wrap gap-3">
				{#if canCopy}
					<button class="button" onclick={copy}>Copy key</button>
				{/if}
				<button class="button" onclick={() => (made = undefined)}>Done</button>
			</div>
			<div class="mt-3">
				{#if copying.error}<Notice>Copying failed. Select the text and copy it.</Notice>{/if}
				{#if copying.done}<Notice tone="done">{copying.done}</Notice>{/if}
			</div>
		</div>
	{/if}
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Your keys</h2>
	{#if revoking.error}<div class="mt-3"><Notice>{revoking.error}</Notice></div>{/if}
	{#if revoking.done}<div class="mt-3"><Notice tone="done">{revoking.done}</Notice></div>{/if}
	{#if data.keys.length === 0}
		<p class="mt-3 text-soft">None yet.</p>
	{:else}
		<ul class="mt-2" aria-label="API keys">
			{#each data.keys as item (item.id)}
				<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
					<span class="min-w-0">
						<span class="break-words">{item.name}</span>
						<span class="block text-sm text-soft">
							{item.read_only ? 'Read only.' : 'Reads and changes.'}
							Created {when(item.created_at)}.
							{item.last_used_at ? `Last used ${when(item.last_used_at)}.` : 'Never used.'}
							{#if expired(item.expires_at)}
								<strong class="text-warn">Expired.</strong>
							{:else if item.expires_at}
								Expires {when(item.expires_at)}.
							{:else}
								Doesn't expire.
							{/if}
						</span>
					</span>
					<button
						class="button button-danger shrink-0"
						aria-label="Revoke {item.name}"
						onclick={() => ask(item)}
						disabled={revoking.busy}
					>
						Revoke
					</button>
				</li>
			{/each}
		</ul>
	{/if}
	<p class="mt-3 text-sm text-soft">
		Changing your password or turning on two-step sign-in revokes all of them.
	</p>
</section>

<Confirm
	bind:this={confirm}
	title="Revoke {chosen?.name}?"
	body="Anything using it is refused from now on."
	action="Revoke"
	onconfirm={revoke}
/>
