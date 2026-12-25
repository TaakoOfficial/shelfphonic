<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	const address = `${location.origin}/opds`;
	const syncAddress = `${location.origin}/kosync`;
	const secure = location.protocol === 'https:';

	// Without the right to download, only keeping one's place is on offer.
	const canDownload = session.user?.can_download ?? false;
	let purpose = $state<'opds' | 'koreader'>(canDownload ? 'opds' : 'koreader');
	let name = $state('');
	let accountPassword = $state('');
	let made = $state<{ name: string; password: string; purpose: string }>();
	let madeHeading = $state<HTMLHeadingElement>();
	const creating = new Task();

	async function create(event: SubmitEvent) {
		event.preventDefault();
		const created = await creating.run(async () => {
			made = await ok(
				api.POST('/api/v1/auth/app-passwords', {
					body: { name, purpose, current_password: accountPassword }
				})
			);
			await invalidateAll();
		});
		if (!created) return;
		name = accountPassword = '';
		copying.done = copying.error = '';
		await tick();
		madeHeading?.focus();
	}

	const copying = new Task();
	// The clipboard is only there over HTTPS or on the computer running the server.
	const canCopy = Boolean(navigator.clipboard);
	const copy = (text: string, what: string) =>
		copying.run(() => navigator.clipboard.writeText(text), `${what} copied.`);

	const revoking = new Task();
	let chosen = $state<{ id: string; name: string; purpose: string }>();
	let confirm: Confirm;
	async function ask(item: { id: string; name: string; purpose: string }) {
		chosen = item;
		await tick();
		confirm.open();
	}
	const revoke = () => {
		const item = chosen;
		if (!item) return;
		return revoking.run(async () => {
			await ok(
				api.DELETE('/api/v1/auth/app-passwords/{id}', { params: { path: { id: item.id } } })
			);
			if (made?.name === item.name) made = undefined;
			await invalidateAll();
		}, `${item.name} can no longer sign in.`);
	};
</script>

<svelte:head><title>Reading apps – {instance.name}</title></svelte:head>
<h1 class="title-page">Reading apps</h1>
<p class="mt-2 text-soft">
	E-reader apps can download your ebooks from here, and KOReader can keep your place in step with
	this server. Each signs in with an app password of its own.
</p>

<section class="mt-8">
	<h2 class="title-section">Download books with a catalogue app</h2>
	{#if canDownload}
		<p class="mt-2">
			Apps that support OPDS catalogues can browse, search and download your ebooks. Audiobooks are
			not listed.
		</p>
		<ol class="mt-3 list-decimal space-y-1 pl-5">
			<li>Create an app password below, one for each app or device.</li>
			<li>In the app, add a catalogue with the address here.</li>
			<li>Sign in with your username and the app password, not your account password.</li>
		</ol>
		<dl class="mt-4 grid gap-x-6 gap-y-1 sm:grid-cols-[auto_minmax(0,1fr)]">
			<dt class="text-soft">Catalogue address</dt>
			<dd class="font-mono break-all">{address}</dd>
			<dt class="text-soft">Username</dt>
			<dd class="break-all">{session.user?.username}</dd>
		</dl>
		{#if canCopy}
			<button class="button mt-3" onclick={() => copy(address, 'Address')}>Copy address</button>
		{/if}
	{:else}
		<p class="mt-2">
			Your account isn't allowed to download files, so apps can't use the catalogue. An
			administrator can change this under People.
		</p>
	{/if}
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Keep your place with KOReader</h2>
	<p class="mt-2">
		KOReader's progress sync can use this server, so that a book carries on where you left it here
		or on another device. It is off until you create a password for it. It hasn't been tried on a
		real device yet.
	</p>
	<ol class="mt-3 list-decimal space-y-1 pl-5">
		<li>Create a password below for <em>KOReader progress sync</em>.</li>
		<li>
			In KOReader, open a book, find <em>Progress sync</em> in the menu and set
			<em>Custom sync server</em> to the address here.
		</li>
		<li>
			Choose <em>Login</em>, not Register, with your username and that password. Leave the document
			matching method on <em>Binary</em>.
		</li>
	</ol>
	<dl class="mt-4 grid gap-x-6 gap-y-1 sm:grid-cols-[auto_minmax(0,1fr)]">
		<dt class="text-soft">Sync server address</dt>
		<dd class="font-mono break-all">{syncAddress}</dd>
		<dt class="text-soft">Username</dt>
		<dd class="break-all">{session.user?.username}</dd>
	</dl>
	{#if canCopy}
		<button class="button mt-3" onclick={() => copy(syncAddress, 'Address')}>
			Copy sync address
		</button>
	{/if}
	<p class="mt-3 text-sm text-soft">
		PDF and comic pages carry over exactly. In an EPUB, expect to land in the right chapter or near
		the right point, not on the same line.
	</p>
</section>

{#if !secure}
	<p class="mt-6 border-l-2 border-warn py-1 pl-3 text-warn">
		This server doesn't use HTTPS, so anyone on the network in between can read the password an app
		sends. Use it on a network you trust, or set up HTTPS first.
	</p>
{/if}

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">New app password</h2>
	<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={create}>
		{#if canDownload}
			<fieldset class="flex flex-col gap-2">
				<legend class="mb-2 font-medium">What it is for</legend>
				<label class="flex items-center gap-2">
					<input type="radio" bind:group={purpose} value="opds" />
					A catalogue app (OPDS)
				</label>
				<label class="flex items-center gap-2">
					<input type="radio" bind:group={purpose} value="koreader" />
					KOReader progress sync
				</label>
			</fieldset>
		{/if}
		<Field
			label="Name"
			hint="Where you will use it, such as the name of the device."
			bind:value={name}
			maxlength={100}
			required
		/>
		{#if data.account.has_password}
			<Field
				label="Your account password"
				type="password"
				bind:value={accountPassword}
				autocomplete="current-password"
				required
			/>
		{:else}
			<p class="text-sm text-soft">
				Your account has no password, so this works only within ten minutes of signing in.
			</p>
		{/if}
		{#if creating.error}<Notice>{creating.error}</Notice>{/if}
		<button class="button button-main self-start" disabled={creating.busy}>Create</button>
	</form>

	{#if made}
		<div class="panel mt-6 p-4 sm:p-5">
			<h3 class="font-semibold" tabindex="-1" bind:this={madeHeading}>
				Password for {made.name}
			</h3>
			<p class="mt-3 font-mono text-xl tracking-wide break-all">{made.password}</p>
			<p class="mt-2 text-sm text-soft">
				Type it into the app now. It won't be shown again.
				{made.purpose === 'koreader' ? 'Type it exactly as shown.' : 'The dashes are optional.'}
			</p>
			<div class="mt-4 flex flex-wrap gap-3">
				{#if canCopy}
					<button class="button" onclick={() => copy(made?.password ?? '', 'Password')}>
						Copy password
					</button>
				{/if}
				<button class="button" onclick={() => (made = undefined)}>Done</button>
			</div>
		</div>
	{/if}
	<div class="mt-3">
		{#if copying.error}<Notice>Copying failed. Select the text and copy it.</Notice>{/if}
		{#if copying.done}<Notice tone="done">{copying.done}</Notice>{/if}
	</div>
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">App passwords</h2>
	{#if revoking.error}<div class="mt-3"><Notice>{revoking.error}</Notice></div>{/if}
	{#if revoking.done}<div class="mt-3"><Notice tone="done">{revoking.done}</Notice></div>{/if}
	{#if data.passwords.length === 0}
		<p class="mt-3 text-soft">None yet. No app can sign in as you.</p>
	{:else}
		<ul class="mt-2" aria-label="App passwords">
			{#each data.passwords as item (item.id)}
				<li class="flex items-center justify-between gap-4 border-b border-line py-3">
					<span class="min-w-0">
						<span class="break-words">{item.name}</span>
						<span class="block text-sm text-soft">
							{item.purpose === 'koreader' ? 'KOReader progress sync.' : 'Catalogue.'}
							Created {when(item.created_at)}.
							{item.last_used_at ? `Last used ${when(item.last_used_at)}.` : 'Never used.'}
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
	<p class="mt-3 text-sm text-soft">Changing your account password revokes all of them.</p>
</section>

<Confirm
	bind:this={confirm}
	title="Revoke {chosen?.name}?"
	body={chosen?.purpose === 'koreader'
		? 'The device using it stops syncing. Places already saved stay.'
		: "The app using it is signed out and can't download anything more. Books already on the device stay there."}
	action="Revoke"
	onconfirm={revoke}
/>
