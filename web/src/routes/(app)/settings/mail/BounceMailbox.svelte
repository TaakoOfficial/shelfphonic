<script lang="ts">
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { mailbox }: { mailbox?: components['schemas']['BounceMailbox'] | null } = $props();
	const id = $props.id();

	type Security = components['schemas']['MailboxSecurity'];
	const ports: Record<Security, string> = { tls: '993', none: '143' };
	// The form starts from what is stored and is then the person's own.
	const start = untrack(() => mailbox);
	let host = $state(start?.host ?? '');
	let security = $state<Security>(start?.security ?? 'tls');
	let port = $state(String(start?.port ?? ports.tls));
	let username = $state(start?.username ?? '');
	let password = $state('');
	let folder = $state(start?.folder ?? 'INBOX');
	let enabled = $state(start?.enabled ?? true);

	/** A port that was only the usual one follows the kind of security. */
	function securityChanged() {
		if (Object.values(ports).includes(port)) port = ports[security];
	}

	const saving = new Task();
	async function save(event: SubmitEvent) {
		event.preventDefault();
		const saved = await saving.run(async () => {
			const body = {
				host,
				port: Number(port),
				security,
				username,
				password: password || null,
				folder,
				enabled
			};
			await ok(api.PUT('/api/v1/email/bounce-mailbox', { body }));
			await invalidateAll();
		}, 'Saved.');
		if (saved) password = '';
	}

	const checking = new Task();
	let found = $state('');
	function check() {
		found = '';
		void checking.run(async () => {
			const result = await ok(api.POST('/api/v1/email/bounce-mailbox/check'));
			await invalidateAll();
			if (result.error) throw new Error(result.error);
			const reports = result.reports === 1 ? '1 report' : `${result.reports} reports`;
			found = `The mailbox was read. ${result.reports ? reports : 'Nothing new'} found.`;
		});
	}

	const removing = new Task();
	let confirm: Confirm;
	function remove() {
		void removing.run(async () => {
			await ok(api.DELETE('/api/v1/email/bounce-mailbox'));
			host = username = password = saving.done = found = '';
			await invalidateAll();
		}, 'The mailbox is forgotten and no longer read.');
	}
</script>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Mailbox for bounce reports</h2>
	<p class="mt-2 text-soft">
		A mail server can accept a message and report later that it couldn't deliver it. That report
		goes to the sender's address. With the IMAP details of that mailbox, this server reads the
		reports every few minutes. It changes and deletes nothing there.
	</p>
	{#if mailbox}
		<p class="mt-3">
			{mailbox.checked_at ? `Last read ${when(mailbox.checked_at)}.` : 'Not read yet.'}
		</p>
		{#if mailbox.error}<div class="mt-3"><Notice>{mailbox.error}</Notice></div>{/if}
	{/if}
	<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={save}>
		<Field label="IMAP server" bind:value={host} maxlength={253} autocapitalize="none" required />
		<div class="flex flex-col gap-1.5">
			<label for="{id}-security" class="font-medium">IMAP security</label>
			<select id="{id}-security" class="field" bind:value={security} onchange={securityChanged}>
				<option value="tls">TLS</option>
				<option value="none">None, without encryption</option>
			</select>
		</div>
		{#if security === 'none'}
			<p class="text-warn">
				The password and the mail can be read on the way. This only works for a server on a network
				listed in SHELFPHONIC_SMTP_ALLOW.
			</p>
		{/if}
		<Field label="IMAP port" type="number" bind:value={port} min={1} max={65535} required />
		<Field
			label="Mailbox user name"
			bind:value={username}
			autocomplete="off"
			autocapitalize="none"
			maxlength={500}
			required
		/>
		<Field
			label="Mailbox password"
			type="password"
			hint={mailbox?.has_password
				? 'Leave empty to keep the stored one. Changing the server, port, security or user name asks for it again.'
				: undefined}
			bind:value={password}
			autocomplete="new-password"
		/>
		<Field label="Folder" bind:value={folder} maxlength={500} required />
		<label class="flex items-center gap-2">
			<input type="checkbox" bind:checked={enabled} />
			Read this mailbox
		</label>
		{#if saving.error}<Notice>{saving.error}</Notice>{/if}
		{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
		<button class="button self-start" disabled={saving.busy}>Save mailbox</button>
	</form>
	<div class="mt-4 flex max-w-md flex-col items-start gap-3">
		{#if checking.error}<Notice>{checking.error}</Notice>{/if}
		{#if found}<Notice tone="done">{found}</Notice>{/if}
		{#if mailbox}
			<div class="flex flex-wrap gap-3">
				<button class="button" onclick={check} disabled={checking.busy}>Read it now</button>
				<button class="button button-danger" onclick={() => confirm.open()}>
					Forget the mailbox
				</button>
			</div>
		{/if}
		{#if removing.error}<Notice>{removing.error}</Notice>{/if}
		{#if removing.done}<Notice tone="done">{removing.done}</Notice>{/if}
	</div>
</section>

<Confirm
	bind:this={confirm}
	title="Forget the mailbox?"
	body="Its settings and password are deleted. Addresses already marked stay marked."
	action="Forget it"
	onconfirm={remove}
/>
