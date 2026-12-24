<script lang="ts">
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import Proof from './Proof.svelte';
	import { api, ok, type OwnSignIn } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { device, when } from '#lib/format.ts';
	import { createPasskey, supported } from '#lib/passkeys.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { account }: { account: OwnSignIn } = $props();

	const here = $derived(account.passkey_origin === location.origin && supported());

	let adding = $state(false);
	let name = $state('');
	let password = $state('');
	let code = $state('');
	/** The passkey whose name is being changed. */
	let renaming = $state<string>();
	let newName = $state('');
	let chosen = $state<{ id: string; name: string }>();
	let confirm: Confirm;
	const task = new Task();

	function focus(node: HTMLElement) {
		node.focus();
	}

	function open(yes: boolean) {
		adding = yes;
		name = yes ? device(navigator.userAgent) : '';
		password = code = task.error = task.done = '';
	}

	async function add(event: SubmitEvent) {
		event.preventDefault();
		const added = await task.run(async () => {
			const { ceremony, options } = await ok(
				api.POST('/api/v1/auth/passkeys/start', { body: { password, code: code || null } })
			);
			// A used code can't be sent twice, so ask for a new one if this goes wrong.
			code = '';
			const body = { ceremony, name, credential: await createPasskey(options) };
			await ok(api.POST('/api/v1/auth/passkeys', { body }));
			await invalidateAll();
		});
		if (added) {
			open(false);
			task.done = 'Passkey added.';
		}
	}

	async function rename(event: SubmitEvent) {
		event.preventDefault();
		const id = renaming;
		if (!id) return;
		const renamed = await task.run(async () => {
			const params = { path: { id } };
			await ok(api.PATCH('/api/v1/auth/passkeys/{id}', { params, body: { name: newName } }));
			await invalidateAll();
		});
		if (renamed) renaming = undefined;
	}

	async function ask(item: { id: string; name: string }) {
		chosen = item;
		await tick();
		confirm.open();
	}

	async function remove() {
		const item = chosen;
		if (!item) return;
		await task.run(async () => {
			await ok(api.DELETE('/api/v1/auth/passkeys/{id}', { params: { path: { id: item.id } } }));
			await invalidateAll();
		}, `${item.name} is removed. Delete it from your device too.`);
	}
</script>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Passkeys</h2>
	<p class="mt-2 max-w-md text-soft">
		Sign in with your device's screen lock or a security key instead of typing a password. A passkey
		checks that it is you by itself, so no two-step code is asked.
	</p>

	{#if account.passkeys.length}
		<ul class="mt-3" aria-label="Your passkeys">
			{#each account.passkeys as item (item.id)}
				<li class="border-b border-line py-3">
					{#if renaming === item.id}
						<form class="flex max-w-sm flex-col gap-3" onsubmit={rename}>
							<Field label="Name" bind:value={newName} maxlength={100} required />
							<div class="flex flex-wrap gap-3">
								<button class="button button-main" disabled={task.busy}>Save name</button>
								<button type="button" class="button" onclick={() => (renaming = undefined)}>
									Cancel
								</button>
							</div>
						</form>
					{:else}
						<div class="flex flex-wrap items-center justify-between gap-3">
							<span class="min-w-0">
								<span class="break-words">{item.name}</span>
								<span class="block text-sm text-soft">
									Added {when(item.created_at)},
									{item.last_used_at ? `last used ${when(item.last_used_at)}` : 'not used yet'}
								</span>
							</span>
							<span class="flex gap-2">
								<button
									class="button"
									aria-label="Rename {item.name}"
									onclick={() => {
										renaming = item.id;
										newName = item.name;
										task.error = task.done = '';
									}}
								>
									Rename
								</button>
								<button
									class="button button-danger"
									aria-label="Remove {item.name}"
									onclick={() => ask(item)}
									disabled={task.busy}
								>
									Remove
								</button>
							</span>
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}

	{#if !adding && task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
	{#if task.done}<div class="mt-3"><Notice tone="done">{task.done}</Notice></div>{/if}

	{#if !account.passkey_origin}
		<p class="mt-3 max-w-md">
			Passkeys are off on this server. They need a fixed https address: whoever runs the server can
			set <code class="break-all">SHELFPHONIC_PUBLIC_URL</code>.
		</p>
	{:else if account.passkey_origin !== location.origin}
		<p class="mt-3 max-w-md">
			Passkeys work at <a class="link break-all underline" href="{account.passkey_origin}/settings">
				{account.passkey_origin}
			</a>. Open Shelfphonic there to add one.
		</p>
	{:else if !here}
		<p class="mt-3">This browser doesn't support passkeys.</p>
	{:else if adding}
		<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={add}>
			<div>
				<label for="passkey-name" class="font-medium">Passkey name</label>
				<input
					id="passkey-name"
					class="field mt-1.5"
					bind:value={name}
					maxlength="100"
					required
					{@attach focus}
				/>
			</div>
			<Proof
				hasPassword={account.has_password}
				twoFactor={account.two_factor}
				bind:password
				bind:code
			/>
			{#if task.error}<Notice>{task.error}</Notice>{/if}
			<div class="flex flex-wrap gap-3">
				<button class="button button-main" disabled={task.busy}>Create passkey</button>
				<button type="button" class="button" onclick={() => open(false)}>Cancel</button>
			</div>
		</form>
	{:else}
		<button class="button mt-4" onclick={() => open(true)}>Add a passkey</button>
	{/if}
</section>

<Confirm
	bind:this={confirm}
	title="Remove {chosen?.name}?"
	body="It will no longer sign you in here. Devices already signed in stay signed in."
	action="Remove passkey"
	onconfirm={remove}
/>
