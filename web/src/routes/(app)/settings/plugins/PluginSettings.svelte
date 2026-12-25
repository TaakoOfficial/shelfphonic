<script lang="ts">
	/** The fields a plugin's description asks for. */
	import { untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type Plugin, type PluginSetting } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	let { plugin }: { plugin: Plugin } = $props();

	const stored = (): Record<string, unknown> => plugin.values as Record<string, unknown>;
	const initial = (setting: PluginSetting) => {
		if (setting.type === 'secret') return '';
		const value = stored()[setting.key] ?? setting.default;
		if (setting.type === 'boolean') return value === true;
		return value === undefined || value === null ? '' : String(value);
	};
	let values = $state<Record<string, string | boolean>>(
		untrack(() => Object.fromEntries(plugin.settings.map((s) => [s.key, initial(s)])))
	);
	let forget = $state<string[]>([]);
	const saving = new Task();

	async function save(event: SubmitEvent) {
		event.preventDefault();
		const sent: Record<string, unknown> = {};
		for (const setting of plugin.settings) {
			const value = values[setting.key];
			if (setting.type === 'secret') {
				// Left out, a secret stays as it is.
				if (forget.includes(setting.key)) sent[setting.key] = null;
				else if (value !== '') sent[setting.key] = value;
			} else if (setting.type === 'number') {
				if (value !== '') sent[setting.key] = Number(value);
			} else sent[setting.key] = value;
		}
		const saved = await saving.run(async () => {
			await ok(
				api.PUT('/api/v1/plugins/{id}/settings', {
					params: { path: { id: plugin.id } },
					body: { values: sent }
				})
			);
			await invalidateAll();
		}, 'Saved.');
		if (saved) {
			for (const setting of plugin.settings) {
				if (setting.type === 'secret') values[setting.key] = '';
			}
			forget = [];
		}
	}
</script>

<form
	class="mt-5 flex max-w-md flex-col gap-4"
	aria-label="Settings of {plugin.name}"
	onsubmit={save}
>
	<h4 class="font-medium">Settings</h4>
	{#each plugin.settings as setting (setting.key)}
		{const id = $derived(`${plugin.id}-${setting.key}`)}
		{const isSet = $derived(plugin.secrets_set.includes(setting.key))}
		<div class="flex flex-col gap-1.5">
			{#if setting.type === 'boolean'}
				<label class="flex items-center gap-2">
					<input
						type="checkbox"
						bind:checked={() => values[setting.key] === true, (v) => (values[setting.key] = v)}
					/>
					{setting.label}
				</label>
			{:else}
				<label for={id} class="font-medium">{setting.label}</label>
				{#if setting.type === 'choice'}
					<select
						{id}
						class="field"
						required={setting.required}
						bind:value={() => String(values[setting.key]), (v) => (values[setting.key] = v)}
					>
						<option value="">Not set</option>
						{#each setting.options as option (option)}
							<option value={option}>{option}</option>
						{/each}
					</select>
				{:else}
					<input
						{id}
						class="field"
						type={setting.type === 'secret'
							? 'password'
							: setting.type === 'number'
								? 'number'
								: 'text'}
						step={setting.type === 'number' ? 'any' : undefined}
						maxlength={setting.type === 'number' ? undefined : 2000}
						autocomplete="off"
						required={setting.required && !isSet && setting.default == null}
						bind:value={
							() => String(values[setting.key]), (v) => (values[setting.key] = String(v ?? ''))
						}
					/>
				{/if}
			{/if}
			{#if setting.help}<p class="text-sm text-soft">{setting.help}</p>{/if}
			{#if isSet}
				<p class="text-sm text-soft">A value is stored. Leave empty to keep it.</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:group={forget} value={setting.key} />
					Delete the stored {setting.label}
				</label>
			{/if}
		</div>
	{/each}
	{#if saving.error}<Notice>{saving.error}</Notice>{/if}
	{#if saving.done}<Notice tone="done">{saving.done}</Notice>{/if}
	<div>
		<button class="button" disabled={saving.busy}>Save settings</button>
	</div>
</form>
