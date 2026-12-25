<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { invalidateAll } from '$app/navigation';
	import Passkeys from './Passkeys.svelte';
	import ProviderAccount from './ProviderAccount.svelte';
	import TwoFactor from './TwoFactor.svelte';
	import { api, ok } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { device, when } from '#lib/format.ts';
	import { queue } from '#lib/queue.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	let theme = $state(localStorage.getItem('theme') ?? 'system');
	function setTheme(choice: string) {
		theme = choice;
		if (choice === 'system') localStorage.removeItem('theme');
		else localStorage.setItem('theme', choice);
		const systemLight = matchMedia('(prefers-color-scheme: light)').matches;
		const light = choice === 'system' ? systemLight : choice === 'light';
		document.documentElement.dataset.theme = light ? 'light' : 'dark';
	}

	let current = $state('');
	let next = $state('');
	let keepEmail = $state(true);
	const changing = new Task();
	async function changePassword(event: SubmitEvent) {
		event.preventDefault();
		const changed = await changing.run(async () => {
			await ok(
				api.POST('/api/v1/auth/password', {
					body: { current_password: current, new_password: next, keep_email: keepEmail }
				})
			);
			await invalidateAll();
		}, 'Password saved. Your other devices are signed out, and app passwords and API keys revoked.');
		if (changed) current = next = '';
	}

	const devices = new Task();
	const revoke = (id: string) =>
		devices.run(async () => {
			await ok(api.DELETE('/api/v1/auth/sessions/{id}', { params: { path: { id } } }));
			await invalidateAll();
		});
	const signOut = () =>
		devices.run(async () => {
			await ok(api.POST('/api/v1/auth/logout', { body: {} }));
			await session.clearDevice();
			// The queue names books, so it goes with the copies.
			queue.clear();
			// A fresh page, so nothing of this account stays in memory for the next person.
			location.assign('/login');
		});
</script>

<svelte:head><title>Your account – {instance.name}</title></svelte:head>
<div class="flex flex-wrap items-center justify-between gap-4">
	<h1 class="title-page">{session.user?.username}</h1>
	<button class="button" onclick={signOut} disabled={devices.busy}>Sign out</button>
</div>

<p class="mt-2 text-sm text-soft">Signing out removes what you have kept on this device.</p>

<section class="mt-8">
	<label for="theme" class="title-section font-serif">Appearance</label>
	<select
		id="theme"
		class="field mt-3 max-w-xs"
		value={theme}
		onchange={(e) => setTheme(e.currentTarget.value)}
	>
		<option value="system">Same as this device</option>
		<option value="dark">Dark</option>
		<option value="light">Light</option>
	</select>
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Password</h2>
	<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={changePassword}>
		{#if data.account.has_password}
			<Field
				label="Current password"
				type="password"
				bind:value={current}
				autocomplete="current-password"
				required
			/>
		{:else}
			<p class="text-soft">
				Your account has no password. You can set one within ten minutes of signing in.
			</p>
		{/if}
		<Field
			label="New password"
			type="password"
			hint="At least 10 characters."
			bind:value={next}
			minlength={10}
			autocomplete="new-password"
			required
		/>
		{#if data.email.address}
			<label class="flex items-start gap-3">
				<input type="checkbox" class="mt-1" bind:checked={keepEmail} />
				<span class="min-w-0 break-words">
					Keep {data.email.address} for password resets and notices
					<span class="block text-sm text-soft">Untick this if the address isn't yours.</span>
				</span>
			</label>
		{/if}
		{#if changing.error}<Notice>{changing.error}</Notice>{/if}
		{#if changing.done}<Notice tone="done">{changing.done}</Notice>{/if}
		<button class="button self-start" disabled={changing.busy}>
			{data.account.has_password ? 'Change password' : 'Set password'}
		</button>
	</form>
</section>

<Passkeys account={data.account} />

<ProviderAccount account={data.account} />

<TwoFactor status={data.twoFactor} hasPassword={data.account.has_password} />

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Signed-in devices</h2>
	{#if devices.error}<div class="mt-3"><Notice>{devices.error}</Notice></div>{/if}
	<ul class="mt-2">
		{#each data.sessions as item (item.id)}
			<li class="flex items-center justify-between gap-4 border-b border-line py-3">
				<span class="min-w-0">
					<span class="break-words">{device(item.client_name)}</span>
					<span class="block text-sm text-soft">
						{item.current ? 'This device' : `Last used ${when(item.last_used_at)}`}, from {item.ip}
					</span>
				</span>
				{#if !item.current}
					<button class="button shrink-0" onclick={() => revoke(item.id)} disabled={devices.busy}>
						Sign out
					</button>
				{/if}
			</li>
		{/each}
	</ul>
</section>
