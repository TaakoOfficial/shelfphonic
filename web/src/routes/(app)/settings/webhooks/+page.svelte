<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import WebhookForm from './WebhookForm.svelte';
	import { labelOf, type Event, type Webhook } from './events.ts';
	import { api, ok } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { data } = $props();

	type Values = { name: string; url: string; events: Event[] };

	let made = $state<{ id: string; name: string; secret: string }>();
	let madeHeading = $state<HTMLHeadingElement>();
	async function showSecret(id: string, name: string, secret: string) {
		made = { id, name, secret };
		copying.done = copying.error = '';
		await tick();
		madeHeading?.focus();
	}

	async function add(values: Values) {
		const created = await ok(api.POST('/api/v1/webhooks', { body: values }));
		await invalidateAll();
		await showSecret(created.id, created.name, created.secret);
	}

	let editing = $state('');
	async function change(id: string, values: Values) {
		await ok(
			api.PATCH('/api/v1/webhooks/{id}', {
				params: { path: { id } },
				body: { name: values.name, events: values.events, url: values.url || undefined }
			})
		);
		editing = '';
		await invalidateAll();
	}

	const acting = new Task();
	const test = (hook: Webhook) =>
		acting.run(async () => {
			const tried = await ok(
				api.POST('/api/v1/webhooks/{id}/test', { params: { path: { id: hook.id } } })
			);
			await invalidateAll();
			const result = tried.last_delivery;
			if (result && !result.ok) throw new Error(`${hook.name}: ${result.error}`);
		}, `${hook.name} received the test.`);
	const toggle = (hook: Webhook) =>
		acting.run(
			async () => {
				await ok(
					api.PATCH('/api/v1/webhooks/{id}', {
						params: { path: { id: hook.id } },
						body: { enabled: !hook.enabled }
					})
				);
				await invalidateAll();
			},
			`${hook.name} is ${hook.enabled ? 'off' : 'on'}.`
		);

	let chosen = $state<{ hook: Webhook; what: 'remove' | 'secret' }>();
	let confirm: Confirm;
	async function ask(hook: Webhook, what: 'remove' | 'secret') {
		chosen = { hook, what };
		await tick();
		confirm.open();
	}
	function confirmed() {
		const picked = chosen;
		if (!picked) return;
		const { hook, what } = picked;
		const params = { path: { id: hook.id } };
		void acting.run(
			async () => {
				if (what === 'remove') {
					await ok(api.DELETE('/api/v1/webhooks/{id}', { params }));
					if (made?.id === hook.id) made = undefined;
					await invalidateAll();
				} else {
					const renewed = await ok(api.POST('/api/v1/webhooks/{id}/secret', { params }));
					await showSecret(hook.id, hook.name, renewed.secret);
				}
			},
			what === 'remove' ? `${hook.name} is removed.` : ''
		);
	}

	const copying = new Task();
	const canCopy = Boolean(navigator.clipboard);
	const copy = () =>
		copying.run(() => navigator.clipboard.writeText(made?.secret ?? ''), 'Secret copied.');
</script>

<svelte:head><title>Webhooks – {instance.name}</title></svelte:head>
<h1 class="title-page">Webhooks</h1>
<p class="mt-2 text-soft">
	The server sends a small JSON message to an address of yours when something happens. Each message
	is signed with the webhook's secret, so that the receiver can tell it came from here. A delivery
	that fails is tried twice more. Messages waiting to be sent are kept if the server restarts.
</p>

<section class="mt-8 border-t border-line pt-6">
	<h2 class="title-section">Your webhooks</h2>
	{#if acting.error}<div class="mt-3"><Notice>{acting.error}</Notice></div>{/if}
	{#if acting.done}<div class="mt-3"><Notice tone="done">{acting.done}</Notice></div>{/if}

	{#if made}
		<div class="panel mt-4 p-4 sm:p-5">
			<h3 class="font-semibold break-words" tabindex="-1" bind:this={madeHeading}>
				Signing secret for {made.name}
			</h3>
			<p class="mt-3 font-mono break-all">{made.secret}</p>
			<p class="mt-2 text-sm text-soft">Give it to the receiver now. It won't be shown again.</p>
			<div class="mt-4 flex flex-wrap gap-3">
				{#if canCopy}
					<button class="button" onclick={copy}>Copy secret</button>
				{/if}
				<button class="button" onclick={() => (made = undefined)}>Done</button>
			</div>
			<div class="mt-3">
				{#if copying.error}<Notice>Copying failed. Select the text and copy it.</Notice>{/if}
				{#if copying.done}<Notice tone="done">{copying.done}</Notice>{/if}
			</div>
		</div>
	{/if}

	{#if data.webhooks.length === 0}
		<p class="mt-3 text-soft">None yet. Nothing is sent anywhere.</p>
	{:else}
		<ul class="mt-2" aria-label="Webhooks">
			{#each data.webhooks as hook (hook.id)}
				<li class="border-b border-line py-4">
					<h3 class="font-semibold break-words">
						{hook.name}
						{#if !hook.enabled}<span class="font-normal text-soft">(off)</span>{/if}
					</h3>
					<p class="text-sm break-all text-soft">
						{hook.address ?? 'The address can no longer be read. Edit it and renew the secret.'}
					</p>
					<p class="text-sm text-soft">{hook.events.map(labelOf).join(', ')}.</p>
					<p class="mt-1 text-sm break-words">
						{#if hook.last_delivery}
							Last delivery {when(hook.last_delivery.at)}, {labelOf(hook.last_delivery.event)}:
							{#if hook.last_delivery.ok}
								delivered (status {hook.last_delivery.status}).
							{:else}
								<span class="text-warn">failed. {hook.last_delivery.error}</span>
							{/if}
							{#if hook.last_delivery.attempts > 1}Attempt {hook.last_delivery.attempts}.{/if}
						{:else}
							Nothing sent yet.
						{/if}
					</p>
					{#if editing === hook.id}
						<WebhookForm
							webhook={hook}
							save={(values) => change(hook.id, values)}
							oncancel={() => (editing = '')}
						/>
					{:else}
						<div class="mt-3 flex flex-wrap gap-2">
							<button
								class="button"
								aria-label="Send test to {hook.name}"
								onclick={() => test(hook)}
								disabled={acting.busy}
							>
								Send test
							</button>
							<button
								class="button"
								aria-label="Edit {hook.name}"
								onclick={() => (editing = hook.id)}
								disabled={acting.busy}
							>
								Edit
							</button>
							<button
								class="button"
								aria-label="Turn {hook.enabled ? 'off' : 'on'} {hook.name}"
								onclick={() => toggle(hook)}
								disabled={acting.busy}
							>
								{hook.enabled ? 'Turn off' : 'Turn on'}
							</button>
							<button
								class="button"
								aria-label="New secret for {hook.name}"
								onclick={() => ask(hook, 'secret')}
								disabled={acting.busy}
							>
								New secret
							</button>
							<button
								class="button button-danger"
								aria-label="Remove {hook.name}"
								onclick={() => ask(hook, 'remove')}
								disabled={acting.busy}
							>
								Remove
							</button>
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
</section>

<section class="mt-10 border-t border-line pt-6">
	<h2 class="title-section">Add a webhook</h2>
	<WebhookForm save={add} />
</section>

<Confirm
	bind:this={confirm}
	title={chosen?.what === 'remove'
		? `Remove ${chosen.hook.name}?`
		: `New secret for ${chosen?.hook.name}?`}
	body={chosen?.what === 'remove'
		? 'Nothing more is sent to it.'
		: 'The old secret stops working at once, so the receiver needs the new one.'}
	action={chosen?.what === 'remove' ? 'Remove' : 'Replace secret'}
	onconfirm={confirmed}
/>
