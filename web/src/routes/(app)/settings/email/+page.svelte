<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick, untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import type { components } from '#lib/api/schema.d.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();
	const id = $props.id();

	// Changing the address is proved like changing how the account is signed in to.
	let address = $state('');
	let password = $state('');
	let code = $state('');
	let sentCode = $state('');
	const proof = $derived({ current_password: password, code: code || null });

	const saving = new Task();
	async function setAddress(event: SubmitEvent) {
		event.preventDefault();
		const saved = await saving.run(async () => {
			await ok(api.PUT('/api/v1/auth/email', { body: { address, ...proof } }));
			await invalidateAll();
		}, 'A code is on its way to that address.');
		if (saved) address = password = code = '';
	}

	const confirming = new Task();
	async function confirmCode(event: SubmitEvent) {
		event.preventDefault();
		const done = await confirming.run(async () => {
			await ok(api.POST('/api/v1/auth/email/confirm', { body: { code: sentCode } }));
			await invalidateAll();
		}, 'Your address is confirmed.');
		if (done) sentCode = saving.done = '';
	}

	const removing = new Task();
	async function removeAddress(event: SubmitEvent) {
		event.preventDefault();
		const done = await removing.run(async () => {
			await ok(api.POST('/api/v1/auth/email/remove', { body: proof }));
			await invalidateAll();
		});
		if (done) password = code = '';
	}

	// The boxes start from what is stored and are then the person's own.
	let answered = $state(untrack(() => data.email.notifications.request_answered));
	let episodes = $state(untrack(() => data.email.notifications.new_episodes));
	const choosing = new Task();
	function saveChoices(event: SubmitEvent) {
		event.preventDefault();
		void choosing.run(async () => {
			const body = { request_answered: answered, new_episodes: episodes };
			await ok(api.PUT('/api/v1/auth/notifications', { body }));
			await invalidateAll();
		}, 'Saved.');
	}

	const languages: Record<components['schemas']['Language'], string> = {
		en: 'English',
		es: 'Español',
		fr: 'Français',
		de: 'Deutsch'
	};
	let language = $state(untrack(() => data.email.language));
	const speaking = new Task();
	function saveLanguage(event: SubmitEvent) {
		event.preventDefault();
		void speaking.run(async () => {
			await ok(api.PUT('/api/v1/auth/email/language', { body: { language } }));
			await invalidateAll();
		}, 'Saved.');
	}

	const clearing = new Task();
	function clearBounce(address: string) {
		void clearing.run(async () => {
			await ok(api.POST('/api/v1/auth/email/bounces/clear', { body: { address } }));
			await invalidateAll();
		}, `${address} will be tried again.`);
	}

	let name = $state('');
	let readerAddress = $state('');
	const adding = new Task();
	async function addReader(event: SubmitEvent) {
		event.preventDefault();
		const added = await adding.run(async () => {
			await ok(api.POST('/api/v1/ereaders', { body: { name, address: readerAddress } }));
			await invalidateAll();
		});
		if (added) name = readerAddress = '';
	}

	const forgetting = new Task();
	let chosen = $state<{ id: string; name: string }>();
	let confirm: Confirm;
	async function ask(reader: { id: string; name: string }) {
		chosen = reader;
		await tick();
		confirm.open();
	}
	function forget() {
		const reader = chosen;
		if (!reader) return;
		void forgetting.run(async () => {
			await ok(api.DELETE('/api/v1/ereaders/{id}', { params: { path: { id: reader.id } } }));
			await invalidateAll();
		}, `${reader.name} is removed.`);
	}

	const states = {
		queued: 'Waiting to be sent',
		sending: 'Being sent',
		accepted: 'Accepted by the mail server',
		failed: 'Failed'
	};
	const unfinished = $derived(
		data.sends.some((send) => send.state === 'queued' || send.state === 'sending')
	);
	$effect(() => {
		if (!unfinished) return;
		const timer = setInterval(() => void invalidateAll(), 3000);
		return () => clearInterval(timer);
	});
</script>

<svelte:head><title>Email and e-readers – {instance.name}</title></svelte:head>
<h1 class="title-page">Email and e-readers</h1>

{#snippet prove()}
	{#if data.signIn.has_password}
		<Field
			label="Your password"
			type="password"
			bind:value={password}
			autocomplete="current-password"
			required
		/>
	{/if}
	{#if data.signIn.two_factor}
		<Field
			label="Two-step code"
			hint="From your authenticator app, or a recovery code."
			bind:value={code}
			autocomplete="one-time-code"
			autocapitalize="none"
			spellcheck="false"
			required
		/>
	{/if}
{/snippet}

<section class="mt-8 border-t border-line pt-6">
	<h2 class="title-section">Email address</h2>
	<p class="mt-2 text-soft">
		Notifications go there, and a link to choose a new password if you forget yours.
	</p>
	<p class="mt-3 break-all">
		{#if data.email.address}
			Your address is <strong>{data.email.address}</strong>.
		{:else}
			You have no confirmed address.
		{/if}
	</p>
	{#if !data.email.available}
		<p class="mt-2 text-soft">This server doesn't send email, so no address can be confirmed.</p>
	{:else}
		{#if data.email.pending}
			<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={confirmCode}>
				<p class="break-all">A code was sent to {data.email.pending}.</p>
				<Field
					label="Code from the email"
					bind:value={sentCode}
					autocomplete="one-time-code"
					autocapitalize="none"
					spellcheck="false"
					required
				/>
				<button class="button button-main self-start" disabled={confirming.busy}>Confirm</button>
			</form>
		{/if}
		<div class="mt-3">
			{#if confirming.error}<Notice>{confirming.error}</Notice>{/if}
			{#if confirming.done}<Notice tone="done">{confirming.done}</Notice>{/if}
		</div>
		<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={setAddress}>
			<Field
				label={data.email.address ? 'New email address' : 'Email address'}
				type="email"
				bind:value={address}
				autocomplete="email"
				maxlength={254}
				required
			/>
			{@render prove()}
			{#if saving.error}<Notice>{saving.error}</Notice>{/if}
			{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
			<button class="button self-start" disabled={saving.busy}>Send a code</button>
		</form>
	{/if}
	{#if data.email.address || data.email.pending}
		<details class="mt-4 max-w-md">
			<summary class="cursor-pointer py-2 font-medium">Remove the address</summary>
			<form class="mt-2 flex flex-col gap-4" onsubmit={removeAddress}>
				{@render prove()}
				{#if removing.error}<Notice>{removing.error}</Notice>{/if}
				<button class="button button-danger self-start" disabled={removing.busy}>
					Remove address
				</button>
			</form>
		</details>
	{/if}
</section>

{#if data.email.bounces.length > 0 || clearing.done}
	<section class="mt-10 border-t border-line pt-6">
		<h2 class="title-section">Mail that didn't arrive</h2>
		<p class="mt-2 text-soft">
			Check the address for mistakes. Once the problem is put right, clear it.
		</p>
		<div class="mt-3">
			{#if clearing.error}<Notice>{clearing.error}</Notice>{/if}
			{#if clearing.done}<Notice tone="done">{clearing.done}</Notice>{/if}
		</div>
		<ul class="mt-2" aria-label="Your addresses that bounced">
			{#each data.email.bounces as bounce (bounce.address)}
				<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
					<span class="min-w-0">
						<span class="font-semibold break-all">{bounce.address}</span>
						<span class={['block text-sm', bounce.blocked ? 'text-warn' : 'text-soft']}>
							{bounce.blocked
								? 'It is marked as not working, so nothing is sent to it.'
								: 'A message was not delivered. Mail is still sent to it.'}
							{when(bounce.last_at)}{bounce.code ? `, code ${bounce.code}` : ''}.
						</span>
					</span>
					<button
						class="button"
						aria-label="Clear {bounce.address}"
						onclick={() => clearBounce(bounce.address)}
						disabled={clearing.busy}
					>
						Clear
					</button>
				</li>
			{/each}
		</ul>
	</section>
{/if}

{#if data.email.available}
	<section class="mt-10 border-t border-line pt-6">
		<h2 class="title-section">Language of email</h2>
		<form class="mt-3 flex max-w-md flex-col gap-3" onsubmit={saveLanguage}>
			<div class="flex flex-col gap-1.5">
				<label for="{id}-language" class="font-medium">Send my email in</label>
				<select
					id="{id}-language"
					class="field"
					aria-describedby="{id}-language-hint"
					bind:value={language}
				>
					{#each Object.entries(languages) as [code, label] (code)}
						<option value={code} lang={code}>{label}</option>
					{/each}
				</select>
				<p id="{id}-language-hint" class="text-sm text-soft">
					This is for email only. The app itself is in English.
				</p>
			</div>
			{#if speaking.error}<Notice>{speaking.error}</Notice>{/if}
			{#if speaking.done}<Notice tone="done">{speaking.done}</Notice>{/if}
			<button class="button self-start" disabled={speaking.busy}>Save language</button>
		</form>
	</section>
{/if}

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Notifications</h2>
	{#if !data.email.available}
		<p class="mt-2 text-soft">This server doesn't send email.</p>
	{:else if !data.email.address}
		<p class="mt-2 text-soft">Confirm an email address to choose what you are told.</p>
	{:else}
		<form class="mt-3 flex max-w-md flex-col gap-3" onsubmit={saveChoices}>
			<fieldset class="flex flex-col gap-2">
				<legend class="mb-2 font-medium">Email me when</legend>
				<label class="flex items-center gap-2">
					<input type="checkbox" bind:checked={answered} />
					A book I asked for is answered
				</label>
				<label class="flex items-center gap-2">
					<input type="checkbox" bind:checked={episodes} />
					A podcast has new episodes
				</label>
			</fieldset>
			{#if choosing.error}<Notice>{choosing.error}</Notice>{/if}
			{#if choosing.done}<Notice tone="done">{choosing.done}</Notice>{/if}
			<button class="button self-start" disabled={choosing.busy}>Save</button>
		</form>
	{/if}
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">E-readers</h2>
	{#if !session.user?.can_download}
		<p class="mt-2 text-soft">
			Your account isn't allowed to download, so books can't be sent from it.
		</p>
	{:else if !data.readers.available}
		<p class="mt-2 text-soft">This server doesn't send email, so books can't be sent.</p>
	{:else}
		<p class="mt-2 text-soft">
			An ebook or comic of up to {data.readers.max_bytes / (1024 * 1024)} MB can be sent from its page.
			Many services only take mail from senders you have approved: for a Kindle, add the server's sender
			address to your approved list at Amazon.
		</p>
	{/if}
	<div class="mt-3">
		{#if forgetting.error}<Notice>{forgetting.error}</Notice>{/if}
		{#if forgetting.done}<Notice tone="done">{forgetting.done}</Notice>{/if}
	</div>
	{#if data.readers.devices.length > 0}
		<ul class="mt-2" aria-label="Your e-readers">
			{#each data.readers.devices as reader (reader.id)}
				<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
					<span class="min-w-0">
						<span class="font-semibold break-words">{reader.name}</span>
						<span class="block text-sm break-all text-soft">{reader.address}</span>
					</span>
					<button
						class="button button-danger"
						aria-label="Remove {reader.name}"
						onclick={() => ask(reader)}
						disabled={forgetting.busy}
					>
						Remove
					</button>
				</li>
			{/each}
		</ul>
	{/if}
	{#if session.user?.can_download && data.readers.available && data.readers.devices.length < 5}
		<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={addReader}>
			<Field label="Device name" bind:value={name} maxlength={60} required />
			<Field
				label="Device's email address"
				type="email"
				bind:value={readerAddress}
				maxlength={254}
				required
			/>
			{#if adding.error}<Notice>{adding.error}</Notice>{/if}
			<button class="button self-start" disabled={adding.busy}>Add e-reader</button>
		</form>
	{/if}
</section>

{#if data.sends.length > 0}
	<section class="mt-10 border-t border-line pt-6">
		<h2 class="title-section">Sent lately</h2>
		<p class="mt-2 text-soft">
			“Accepted” means the mail server took the message. Whether it reaches the device isn't
			reported.
		</p>
		<ul class="mt-2" aria-label="Sent books" aria-live="polite">
			{#each data.sends as send (send.id)}
				<li class="border-b border-line py-3">
					<p class="font-semibold break-words">{send.title}</p>
					<p class="text-sm break-words text-soft">To {send.device}, {when(send.created_at)}</p>
					<p class={['text-sm break-words', send.state === 'failed' && 'text-warn']}>
						{states[send.state]}{send.error ? `: ${send.error}` : '.'}
					</p>
				</li>
			{/each}
		</ul>
	</section>
{/if}

<Confirm
	bind:this={confirm}
	title="Remove {chosen?.name}?"
	body="Nothing more can be sent to it until you add it again."
	action="Remove"
	onconfirm={forget}
/>
