<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { page } from '$app/state';
	import Proof from './Proof.svelte';
	import { api, ok, type OwnSignIn } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { problemWith } from '#lib/sso.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { account }: { account: OwnSignIn } = $props();

	/** Set when coming back from the provider. */
	const result = page.url.searchParams.get('sso');
	const name = $derived(account.provider ?? 'your provider');

	let step = $state<'none' | 'link' | 'unlink'>('none');
	let password = $state('');
	let code = $state('');
	const task = new Task();

	function open(next: typeof step) {
		step = next;
		password = code = task.error = task.done = '';
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		const body = { password, code: code || null };
		if (step === 'link') {
			await task.run(async () => {
				const { url } = await ok(api.POST('/api/v1/auth/oidc/link', { body }));
				location.assign(url);
			});
			return;
		}
		const unlinked = await task.run(async () => {
			await ok(api.POST('/api/v1/auth/oidc/unlink', { body }));
			await invalidateAll();
		});
		if (unlinked) {
			open('none');
			task.done = 'Unlinked.';
		}
	}
</script>

{#if account.provider || account.linked_as}
	<section class="mt-10 border-t border-line pt-6">
		<h2 class="title-section">Sign in with {name}</h2>
		{#if result === 'linked' && account.linked_as}
			<div class="mt-3"><Notice tone="done">Your account is linked.</Notice></div>
		{:else if problemWith(result)}
			<div class="mt-3"><Notice>{problemWith(result)}</Notice></div>
		{/if}
		{#if task.done}<div class="mt-3"><Notice tone="done">{task.done}</Notice></div>{/if}
		<p class="mt-2 max-w-md">
			{#if account.linked_as}
				Linked to <span class="break-all">{account.linked_as}</span>. Signing in there signs you in
				here without your password.
			{:else}
				Link your account to sign in without typing your Shelfphonic password.
			{/if}
			<span class="block text-soft">
				{account.two_factor
					? 'Your two-step code is still asked for afterwards.'
					: 'If you turn on two-step sign-in here, its code is asked for afterwards too.'}
			</span>
		</p>
		{#if step === 'none'}
			{#if account.linked_as}
				<button class="button button-danger mt-4" onclick={() => open('unlink')}>Unlink</button>
			{:else}
				<button class="button mt-4" onclick={() => open('link')}>Link account</button>
			{/if}
		{:else}
			<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={submit}>
				<Proof
					hasPassword={account.has_password}
					twoFactor={account.two_factor}
					bind:password
					bind:code
				/>
				{#if task.error}<Notice>{task.error}</Notice>{/if}
				<div class="flex flex-wrap gap-3">
					<button
						class={['button', step === 'unlink' ? 'button-danger' : 'button-main']}
						disabled={task.busy}
					>
						{step === 'link' ? `Continue to ${name}` : 'Unlink account'}
					</button>
					<button type="button" class="button" onclick={() => open('none')}>Cancel</button>
				</div>
			</form>
		{/if}
	</section>
{/if}
