<script lang="ts">
	import { tick } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import PluginImport from './PluginImport.svelte';
	import PluginSettings from './PluginSettings.svelte';
	import { kindText, permissionText, statusText } from './words.ts';
	import { api, ok, type Library, type Plugin } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	let { plugin, libraries }: { plugin: Plugin; libraries: Library[] } = $props();

	const params = $derived({ path: { id: plugin.id } });
	const approved = $derived(plugin.status !== 'pending' && plugin.status !== 'incompatible');
	const acting = new Task();

	let secret = $state('');
	let secretHeading = $state<HTMLHeadingElement>();
	async function show(value: string) {
		secret = value;
		copying.done = copying.error = '';
		await tick();
		secretHeading?.focus();
	}
	const copying = new Task();
	const canCopy = Boolean(navigator.clipboard);
	const copy = () => copying.run(() => navigator.clipboard.writeText(secret), 'Secret copied.');

	const approve = () =>
		acting.run(async () => {
			const given = await ok(
				api.POST('/api/v1/plugins/{id}/approve', { params, body: { digest: plugin.digest } })
			);
			await invalidateAll();
			if (given.secret) await show(given.secret);
		}, `${plugin.name} is approved.`);

	const toggle = () => {
		const enabled = plugin.status === 'off';
		return acting.run(
			async () => {
				await ok(api.PATCH('/api/v1/plugins/{id}', { params, body: { enabled } }));
				await invalidateAll();
			},
			`${plugin.name} is ${enabled ? 'on' : 'off'}.`
		);
	};

	const test = () =>
		acting.run(async () => {
			const tried = await ok(api.POST('/api/v1/plugins/{id}/test', { params }));
			await invalidateAll();
			if (tried.last_call && !tried.last_call.ok) throw new Error(tried.last_call.error ?? '');
		}, `${plugin.name} answered.`);

	const refresh = () =>
		acting.run(async () => {
			await ok(api.POST('/api/v1/plugins/{id}/refresh', { params }));
			await invalidateAll();
		}, 'Its description was read again.');

	let ran = $state('');
	const run = () => {
		ran = '';
		return acting.run(async () => {
			const report = await ok(api.POST('/api/v1/plugins/{id}/run', { params }));
			await invalidateAll();
			const scanned = report.scanned.length ? [`Scanning ${report.scanned.join(', ')}.`] : [];
			const said = [...scanned, ...report.done, ...report.refused];
			ran = said.join(' ') || 'Nothing was asked for.';
		});
	};

	const download = () =>
		acting.run(async () => {
			const file = await ok<Blob>(
				api.POST('/api/v1/plugins/{id}/export', { params, parseAs: 'blob' })
			);
			const address = URL.createObjectURL(file);
			const link = document.createElement('a');
			link.href = address;
			link.download = plugin.export_file_name ?? 'export';
			link.click();
			URL.revokeObjectURL(address);
		}, 'Exported.');

	let chosen = $state<'remove' | 'secret'>('remove');
	let confirm: Confirm;
	async function ask(what: 'remove' | 'secret') {
		chosen = what;
		await tick();
		confirm.open();
	}
	function confirmed() {
		void acting.run(async () => {
			if (chosen === 'remove') {
				await ok(api.DELETE('/api/v1/plugins/{id}', { params }));
				await invalidateAll();
			} else {
				const renewed = await ok(api.POST('/api/v1/plugins/{id}/secret', { params }));
				await show(renewed.secret);
			}
		});
	}
</script>

<li class="border-b border-line py-5">
	<h3 class="font-semibold break-words">
		{plugin.name} <span class="font-normal text-soft">{plugin.version}</span>
	</h3>
	<p class="text-sm font-medium">{statusText[plugin.status]}</p>
	<p class="text-sm break-all text-soft">
		{plugin.address ?? 'The address can no longer be read. Remove it and add it again.'}
	</p>
	{#if plugin.description}<p class="mt-2 break-words">{plugin.description}</p>{/if}
	<p class="mt-2 text-sm text-soft">{plugin.kinds.map(kindText).join(', ')}.</p>

	<details class="mt-2" open={plugin.status === 'pending'}>
		<summary class="cursor-pointer text-sm font-medium">
			{plugin.status === 'pending' ? 'It asks to' : 'What it may do'}
		</summary>
		<ul class="mt-1 list-disc pl-5 text-sm" aria-label="Permissions of {plugin.name}">
			{#each plugin.permissions as permission (permission)}
				<li>{permissionText(permission)}</li>
			{/each}
		</ul>
	</details>

	{#if plugin.last_call}
		<p class="mt-2 text-sm break-words">
			Last request {when(plugin.last_call.at)}:
			{#if plugin.last_call.ok}answered.{:else}
				<span class="text-warn">failed. {plugin.last_call.error}</span>
			{/if}
		</p>
	{/if}

	{#if acting.error}<div class="mt-3"><Notice>{acting.error}</Notice></div>{/if}
	{#if acting.done}<div class="mt-3"><Notice tone="done">{acting.done}</Notice></div>{/if}
	{#if ran}<div class="mt-3"><Notice tone="done">{ran}</Notice></div>{/if}

	{#if secret}
		<div class="panel mt-4 p-4 sm:p-5">
			<h4 class="font-semibold break-words" tabindex="-1" bind:this={secretHeading}>
				Signing secret for {plugin.name}
			</h4>
			<p class="mt-3 font-mono break-all">{secret}</p>
			<p class="mt-2 text-sm text-soft">Give it to the plugin now. It won't be shown again.</p>
			<div class="mt-4 flex flex-wrap gap-3">
				{#if canCopy}<button class="button" onclick={copy}>Copy secret</button>{/if}
				<button class="button" onclick={() => (secret = '')}>Done</button>
			</div>
			<div class="mt-3">
				{#if copying.error}<Notice>Copying failed. Select the text and copy it.</Notice>{/if}
				{#if copying.done}<Notice tone="done">{copying.done}</Notice>{/if}
			</div>
		</div>
	{/if}

	<div class="mt-3 flex flex-wrap gap-2">
		{#if plugin.status === 'pending'}
			<button
				class="button button-main"
				aria-label="Approve {plugin.name}"
				onclick={approve}
				disabled={acting.busy}
			>
				Approve
			</button>
		{:else if approved}
			<button
				class="button"
				aria-label="Turn {plugin.status === 'off' ? 'on' : 'off'} {plugin.name}"
				onclick={toggle}
				disabled={acting.busy}
			>
				{plugin.status === 'off' ? 'Turn on' : 'Turn off'}
			</button>
			<button
				class="button"
				aria-label="Send test to {plugin.name}"
				onclick={test}
				disabled={acting.busy}
			>
				Send test
			</button>
		{/if}
		<button
			class="button"
			aria-label="Check for changes to {plugin.name}"
			onclick={refresh}
			disabled={acting.busy}
		>
			Check for changes
		</button>
		{#if approved}
			<button
				class="button"
				aria-label="New secret for {plugin.name}"
				onclick={() => ask('secret')}
				disabled={acting.busy}
			>
				New secret
			</button>
		{/if}
		<button
			class="button button-danger"
			aria-label="Remove {plugin.name}"
			onclick={() => ask('remove')}
			disabled={acting.busy}
		>
			Remove
		</button>
	</div>

	{#if approved && plugin.settings.length > 0}
		<!-- Built again when the description changes, so that the fields are the current ones. -->
		{#key plugin.digest}<PluginSettings {plugin} />{/key}
	{/if}

	{#if plugin.status === 'on' && plugin.kinds.includes('automation')}
		<div class="mt-5">
			<h4 class="font-medium">Automation</h4>
			<p class="text-sm text-soft">
				{plugin.every_minutes
					? `Runs by itself every ${plugin.every_minutes} minutes.`
					: 'Runs when something happens, or when you ask.'}
			</p>
			<button
				class="button mt-2"
				aria-label="Run now: {plugin.name}"
				onclick={run}
				disabled={acting.busy}
			>
				Run now
			</button>
		</div>
	{/if}

	{#if plugin.status === 'on' && plugin.kinds.includes('export')}
		<div class="mt-5">
			<h4 class="font-medium">Export</h4>
			<button
				class="button mt-2"
				aria-label="Download {plugin.export_file_name} from {plugin.name}"
				onclick={download}
				disabled={acting.busy}
			>
				Download {plugin.export_file_name}
			</button>
		</div>
	{/if}

	{#if plugin.status === 'on' && plugin.kinds.includes('import')}
		<PluginImport {plugin} {libraries} />
	{/if}
</li>

<Confirm
	bind:this={confirm}
	title={chosen === 'remove' ? `Remove ${plugin.name}?` : `New secret for ${plugin.name}?`}
	body={chosen === 'remove'
		? 'Its settings and secret are deleted. Books it added stay.'
		: 'The old secret stops working at once, so the plugin needs the new one.'}
	action={chosen === 'remove' ? 'Remove' : 'Replace secret'}
	onconfirm={confirmed}
/>
