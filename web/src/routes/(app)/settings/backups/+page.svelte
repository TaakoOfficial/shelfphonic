<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const folder = $derived(data.backup.folder);

	// The form starts from what is stored and is then the person's own.
	const start = untrack(() => data.backup.folder);
	let address = $state(start?.address ?? '');
	let username = $state(start?.username ?? '');
	let password = $state('');
	let prune = $state(start?.prune ?? false);

	const saving = new Task();
	async function save(event: SubmitEvent) {
		event.preventDefault();
		const saved = await saving.run(async () => {
			const body = { address, username, password: password || null, prune };
			await ok(api.PUT('/api/v1/backup-destination', { body }));
			await invalidateAll();
		}, 'Saved. The newest snapshot is being sent.');
		if (saved) password = '';
	}

	const testing = new Task();
	function test() {
		void testing.run(async () => {
			const result = await ok(api.POST('/api/v1/backup-destination/test'));
			await invalidateAll();
			if (!result.ok) throw new Error(result.error ?? 'The folder could not be written to.');
		}, 'A file was written there and removed again.');
	}

	const removing = new Task();
	let confirm: Confirm;
	function remove() {
		void removing.run(async () => {
			await ok(api.DELETE('/api/v1/backup-destination'));
			address = username = password = saving.done = testing.done = '';
			prune = false;
			await invalidateAll();
		}, 'The folder is forgotten. What is already there stays.');
	}
</script>

<svelte:head><title>Backups – {instance.name}</title></svelte:head>
<h1 class="title-page">Backups</h1>
<p class="mt-2 text-soft">
	Scheduled snapshots can also be sent to a folder on a WebDAV server, such as Nextcloud. They are
	encrypted before they leave, to a key that only you have the private half of.
</p>

{#if !data.backup.ready}
	<p class="mt-3 wrap-anywhere text-warn">
		Nothing can be sent yet. Set SHELFPHONIC_BACKUP_INTERVAL_HOURS to take snapshots and
		SHELFPHONIC_BACKUP_RECIPIENT to the public key they are encrypted to, then restart the server.
	</p>
{/if}

{#if folder}
	<section class="mt-8 border-t border-line pt-6">
		<h2 class="title-section">Latest copy</h2>
		<p class="mt-2">
			{#if folder.copied_at}
				The newest copy there is of the snapshot taken {when(folder.copied_at)}.
			{:else}
				No copy has been sent there since the server started.
			{/if}
		</p>
		{#if folder.error}<div class="mt-3 wrap-anywhere"><Notice>{folder.error}</Notice></div>{/if}
		<div class="mt-4 flex max-w-md flex-col items-start gap-3">
			{#if testing.error}<Notice>{testing.error}</Notice>{/if}
			{#if testing.done}<Notice tone="done">{testing.done}</Notice>{/if}
			<button class="button" onclick={test} disabled={testing.busy}>Test the folder</button>
		</div>
	</section>
{/if}

{#if data.backup.ready}
	<section class="mt-8 border-t border-line pt-6">
		<h2 class="title-section">WebDAV folder</h2>
		<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={save}>
			<Field
				label="Folder address"
				type="url"
				hint="A folder that exists already."
				bind:value={address}
				maxlength={2000}
				autocapitalize="none"
				required
			/>
			<Field
				label="User name"
				hint="Leave empty if the server asks for no sign-in."
				bind:value={username}
				autocomplete="off"
				autocapitalize="none"
			/>
			<Field
				label="Password"
				type="password"
				hint={folder?.has_password
					? 'Leave empty to keep the stored one. Changing the address or user name asks for it again.'
					: 'An app password, where the server offers one.'}
				bind:value={password}
				autocomplete="new-password"
			/>
			<label class="flex items-center gap-2">
				<input type="checkbox" bind:checked={prune} />
				Remove old copies there, keeping as many as this server keeps
			</label>
			{#if saving.error}<Notice>{saving.error}</Notice>{/if}
			{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
			<button class="button button-main self-start" disabled={saving.busy}>Save</button>
		</form>
	</section>
{/if}

<div class="mt-10 flex flex-col items-start gap-3">
	{#if folder}
		<button class="button button-danger" onclick={() => confirm.open()} disabled={removing.busy}>
			Stop sending there
		</button>
	{/if}
	{#if removing.error}<Notice>{removing.error}</Notice>{/if}
	{#if removing.done}<Notice tone="done">{removing.done}</Notice>{/if}
</div>

<Confirm
	bind:this={confirm}
	title="Stop sending to this folder?"
	body="Its address and password are deleted. The copies already there stay."
	action="Stop sending"
	onconfirm={remove}
/>
