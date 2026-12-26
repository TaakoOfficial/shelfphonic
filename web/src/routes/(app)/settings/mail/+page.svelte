<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';
	import BounceMailbox from './BounceMailbox.svelte';
	import Bounces from './Bounces.svelte';

	let { data } = $props();
	const stored = $derived(data.mail.settings);
	const id = $props.id();

	type Security = components['schemas']['Security'];
	const ports: Record<Security, string> = { tls: '465', starttls: '587', none: '25' };
	// The form starts from what is stored and is then the person's own.
	const start = untrack(() => data.mail.settings);
	let host = $state(start?.host ?? '');
	let security = $state<Security>(start?.security ?? 'starttls');
	let port = $state(String(start?.port ?? ports.starttls));
	let username = $state(start?.username ?? '');
	let password = $state('');
	let from = $state(start?.from_address ?? '');
	let fromName = $state(start?.from_name ?? 'Shelfphonic');
	let largest = $state(String(start?.max_attachment_mb ?? 25));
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
				username: username || null,
				password: password || null,
				from_address: from,
				from_name: fromName,
				enabled,
				max_attachment_mb: Number(largest)
			};
			await ok(api.PUT('/api/v1/email', { body }));
			await invalidateAll();
		}, 'Saved.');
		if (saved) password = '';
	}

	let to = $state('');
	const testing = new Task();
	function test(event: SubmitEvent) {
		event.preventDefault();
		void testing.run(async () => {
			const result = await ok(api.POST('/api/v1/email/test', { body: { to } }));
			if (!result.ok) throw new Error(result.error ?? 'The message was not accepted.');
		}, 'The mail server accepted the message. Check that it arrives.');
	}

	const removing = new Task();
	let confirm: Confirm;
	function remove() {
		void removing.run(async () => {
			await ok(api.DELETE('/api/v1/email'));
			host = username = password = from = '';
			await invalidateAll();
		}, 'The mail server is forgotten. Nothing more is sent.');
	}
</script>

<svelte:head><title>Mail server – {instance.name}</title></svelte:head>
<h1 class="title-page">Mail server</h1>
<p class="mt-2 text-soft">
	An SMTP server lets people send books to e-readers, be told about things, and reset a forgotten
	password.
</p>
{#if !data.mail.public_url}
	<p class="mt-3 text-warn">
		SHELFPHONIC_PUBLIC_URL isn't set, so passwords can't be reset by email and messages have no
		links.
	</p>
{/if}

<section class="mt-8 border-t border-line pt-6">
	<h2 class="title-section">Settings</h2>
	<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={save}>
		<Field label="Server" bind:value={host} maxlength={253} autocapitalize="none" required />
		<div class="flex flex-col gap-1.5">
			<label for="{id}-security" class="font-medium">Security</label>
			<select id="{id}-security" class="field" bind:value={security} onchange={securityChanged}>
				<option value="starttls">STARTTLS</option>
				<option value="tls">TLS</option>
				<option value="none">None, without encryption</option>
			</select>
		</div>
		{#if security === 'none'}
			<p class="text-warn">
				The password, links and books can be read on the way. This only works for a server on a
				network listed in SHELFPHONIC_SMTP_ALLOW.
			</p>
		{/if}
		<Field label="Port" type="number" bind:value={port} min={1} max={65535} required />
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
			hint={stored?.has_password
				? 'Leave empty to keep the stored one. Changing the server, port, security or user name asks for it again.'
				: undefined}
			bind:value={password}
			autocomplete="new-password"
		/>
		<Field label="Sender's address" type="email" bind:value={from} maxlength={254} required />
		<Field label="Sender's name" bind:value={fromName} maxlength={100} />
		<Field
			label="Largest book to send, in MB"
			type="number"
			hint="Many mail servers refuse more than 25."
			bind:value={largest}
			min={1}
			max={100}
			required
		/>
		<label class="flex items-center gap-2">
			<input type="checkbox" bind:checked={enabled} />
			Send email
		</label>
		{#if saving.error}<Notice>{saving.error}</Notice>{/if}
		{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
		<button class="button button-main self-start" disabled={saving.busy}>Save</button>
	</form>
</section>

<BounceMailbox mailbox={data.returned.mailbox} />
<Bounces bounces={data.returned.bounces} />

{#if stored}
	<section class="mt-10 border-t border-line pt-6">
		<h2 class="title-section">Test</h2>
		<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={test}>
			<Field
				label="Send a test message to"
				type="email"
				hint="Uses the saved settings."
				bind:value={to}
				maxlength={254}
				required
			/>
			{#if testing.error}<Notice>{testing.error}</Notice>{/if}
			{#if testing.done}<Notice tone="done">{testing.done}</Notice>{/if}
			<button class="button self-start" disabled={testing.busy}>Send test</button>
		</form>
	</section>

	<section class="mt-10 border-t border-line pt-6">
		<button class="button button-danger" onclick={() => confirm.open()} disabled={removing.busy}>
			Forget the mail server
		</button>
	</section>
{/if}
<div class="mt-3">
	{#if removing.error}<Notice>{removing.error}</Notice>{/if}
	{#if removing.done}<Notice tone="done">{removing.done}</Notice>{/if}
</div>

<Confirm
	bind:this={confirm}
	title="Forget the mail server?"
	body="Its settings and password are deleted, and nothing more is sent."
	action="Forget it"
	onconfirm={remove}
/>
