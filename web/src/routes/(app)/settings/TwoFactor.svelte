<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type TwoFactorSetup, type TwoFactorStatus } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { status, hasPassword }: { status: TwoFactorStatus; hasPassword: boolean } = $props();

	/** Which form is open. */
	let step = $state<'none' | 'password' | 'scan' | 'codes' | 'renew' | 'off'>('none');
	let password = $state('');
	let code = $state('');
	let setup = $state<TwoFactorSetup>();
	let codes = $state<string[]>([]);
	let copied = $state('');
	const task = new Task();

	const list = $derived(codes.join('\n'));
	/** In groups of four, which are easier to type. */
	const grouped = $derived(setup?.secret.match(/.{1,4}/g)?.join(' ') ?? '');

	function open(next: typeof step) {
		step = next;
		password = code = copied = task.error = task.done = '';
		if (next === 'none') {
			setup = undefined;
			codes = [];
		}
	}

	function focus(node: HTMLElement) {
		node.focus();
	}

	async function start(event: SubmitEvent) {
		event.preventDefault();
		await task.run(async () => {
			setup = await ok(api.POST('/api/v1/auth/two-factor/setup', { body: { password } }));
			password = '';
			step = 'scan';
		});
	}

	async function confirm(event: SubmitEvent) {
		event.preventDefault();
		await task.run(async () => {
			({ codes } = await ok(api.POST('/api/v1/auth/two-factor/confirm', { body: { code } })));
			setup = undefined;
			code = '';
			step = 'codes';
			// What an administrator may do can depend on this.
			await session.refresh();
			// Other devices were signed out.
			await invalidateAll();
		});
	}

	async function renew(event: SubmitEvent) {
		event.preventDefault();
		await task.run(async () => {
			const body = { password, code };
			({ codes } = await ok(api.POST('/api/v1/auth/two-factor/recovery-codes', { body })));
			password = code = '';
			step = 'codes';
			await invalidateAll();
		});
	}

	async function turnOff(event: SubmitEvent) {
		event.preventDefault();
		const off = await task.run(async () => {
			await ok(api.POST('/api/v1/auth/two-factor/disable', { body: { password, code } }));
			await session.refresh();
			await invalidateAll();
		});
		if (off) {
			open('none');
			task.done = 'Two-step sign-in is off.';
		}
	}

	async function copy() {
		try {
			await navigator.clipboard.writeText(list);
			copied = 'Copied.';
		} catch {
			copied = "The browser didn't allow copying. Select the codes and copy them yourself.";
		}
	}
</script>

{#snippet passwordField()}
	{#if hasPassword}
		<Field
			label="Current password"
			type="password"
			bind:value={password}
			autocomplete="current-password"
			required
		/>
	{:else}
		<p class="text-sm text-soft">
			Your account has no password, so this works only within ten minutes of signing in.
		</p>
	{/if}
{/snippet}

{#snippet actions(label: string, danger = false)}
	{#if task.error}<Notice>{task.error}</Notice>{/if}
	<div class="flex flex-wrap gap-3">
		<button class={['button', danger ? 'button-danger' : 'button-main']} disabled={task.busy}>
			{label}
		</button>
		<button type="button" class="button" onclick={() => open('none')}>Cancel</button>
	</div>
{/snippet}

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Two-step sign-in</h2>

	{#if step === 'codes'}
		<div class="mt-4 max-w-md">
			<h3 class="font-medium" tabindex="-1" {@attach focus}>Save your recovery codes</h3>
			<p class="mt-1 text-soft">
				Each one signs you in once if you lose your authenticator. They are shown only now, so keep
				them somewhere safe, apart from that device.
			</p>
			<ul
				aria-label="Recovery codes"
				class="panel mt-4 grid grid-cols-1 gap-x-6 gap-y-1 p-4 font-mono sm:grid-cols-2"
			>
				{#each codes as item (item)}<li>{item}</li>{/each}
			</ul>
			<div class="mt-4 flex flex-wrap gap-3">
				{#if navigator.clipboard}
					<button type="button" class="button" onclick={copy}>Copy</button>
				{/if}
				<a
					class="button"
					download="shelfphonic-recovery-codes.txt"
					href="data:text/plain;charset=utf-8,{encodeURIComponent(list + '\n')}"
				>
					Download
				</a>
				<button type="button" class="button button-main" onclick={() => open('none')}>
					I have saved them
				</button>
			</div>
			<p role="status" class="mt-2 text-sm text-soft">{copied}</p>
		</div>
	{:else if status.enabled}
		<p class="mt-2">
			On. Signing in asks for a code from your authenticator app.
			<span class={['block', status.recovery_codes_left <= 2 ? 'text-warn' : 'text-soft']}>
				{status.recovery_codes_left === 1
					? '1 recovery code left.'
					: `${status.recovery_codes_left} recovery codes left.`}
				{#if status.recovery_codes_left <= 2}Make new ones before you run out.{/if}
			</span>
		</p>
		{#if step === 'renew' || step === 'off'}
			<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={step === 'off' ? turnOff : renew}>
				<p class="text-soft">
					{step === 'off'
						? 'Signing in will ask for your password only.'
						: 'The recovery codes you have now will stop working.'}
				</p>
				{@render passwordField()}
				<Field
					label="Code"
					hint="From your authenticator app, or a recovery code."
					bind:value={code}
					autocomplete="one-time-code"
					autocapitalize="none"
					spellcheck="false"
					required
				/>
				{@render actions(step === 'off' ? 'Turn off' : 'Make new codes', step === 'off')}
			</form>
		{:else}
			<div class="mt-4 flex flex-wrap gap-3">
				<button class="button" onclick={() => open('renew')}>New recovery codes</button>
				<button class="button button-danger" onclick={() => open('off')}>Turn off</button>
			</div>
		{/if}
	{:else if step === 'password'}
		<form class="mt-4 flex max-w-sm flex-col gap-4" onsubmit={start}>
			{@render passwordField()}
			{@render actions('Continue')}
		</form>
	{:else if step === 'scan' && setup}
		<div class="mt-4 max-w-sm">
			<p tabindex="-1" {@attach focus}>Scan this with your authenticator app.</p>
			<!-- Always dark on light, which every camera can read. -->
			<svg
				class="mt-3 w-52 max-w-full rounded-md bg-white"
				viewBox="-4 -4 {setup.qr_size + 8} {setup.qr_size + 8}"
				shape-rendering="crispEdges"
				role="img"
				aria-label="QR code for your authenticator app"
			>
				<path d={setup.qr_path} fill="#000" />
			</svg>
			<p class="mt-4">Can't scan it? Add the account by hand with this key, as time-based:</p>
			<p class="mt-1 font-mono break-words select-all" data-testid="totp-key">{grouped}</p>
			<p class="mt-2">
				<a class="link" href={setup.uri}>Open in an authenticator app on this device</a>
			</p>
			<form class="mt-5 flex flex-col gap-4" onsubmit={confirm}>
				<Field
					label="Code from the app"
					hint="The 6 digits it shows now. Turning this on signs out your other devices and removes app passwords, API keys and passkeys, which you can add again."
					bind:value={code}
					inputmode="numeric"
					autocomplete="one-time-code"
					required
				/>
				{@render actions('Turn on')}
			</form>
		</div>
	{:else}
		<p class="mt-2 max-w-md text-soft">
			Ask for a code from an app on your phone as well as your password, so that a stolen password
			isn't enough.
		</p>
		{#if task.done}<div class="mt-3"><Notice tone="done">{task.done}</Notice></div>{/if}
		<button class="button mt-4" onclick={() => open('password')}>Set up</button>
	{/if}
</section>
