<script lang="ts">
	/** How the words of a book are set, and the person's own fonts. */
	import { tick } from 'svelte';
	import { X } from '@lucide/svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { fonts } from '#lib/reader/fonts.svelte.ts';
	import {
		FAMILIES,
		MARGINS,
		ownChoice,
		settings,
		SPACINGS,
		type Flow,
		type Margins,
		type Spacing
	} from '#lib/reader/settings.svelte.ts';

	let add = $state<HTMLInputElement>();
	let said = $state('');

	// A choice this account doesn't have shows as the serif it is drawn in.
	const chosen = $derived(
		Object.hasOwn(FAMILIES, settings.font) ||
			fonts.list.some((f) => ownChoice(f.id) === settings.font)
			? settings.font
			: 'serif'
	);

	async function upload(input: HTMLInputElement) {
		const file = input.files?.[0];
		if (!file) return;
		said = '';
		const id = await fonts.add(file);
		input.value = '';
		if (!id) return;
		settings.set('font', ownChoice(id));
		said = 'Font added.';
	}

	async function remove(id: string) {
		said = '';
		await fonts.remove(id);
		if (fonts.problem) return;
		if (settings.font === ownChoice(id)) settings.set('font', 'serif');
		said = 'Font removed.';
		await tick();
		add?.focus();
	}

	const FLOWS: [Flow, string][] = [
		['paged', 'Pages'],
		['scroll', 'Scrolling']
	];
</script>

<fieldset class="mt-4">
	<legend class="mb-1.5 text-sm text-soft">Layout</legend>
	<div class="flex gap-2">
		{#each FLOWS as [value, label] (value)}
			<label
				class={[
					'button cursor-pointer has-focus-visible:outline-2 has-focus-visible:outline-accent',
					settings.flow === value && 'button-main'
				]}
			>
				<input
					type="radio"
					class="sr-only"
					name="flow"
					{value}
					checked={settings.flow === value}
					onchange={() => settings.set('flow', value)}
				/>
				{label}
			</label>
		{/each}
	</div>
</fieldset>

<div class="mt-4 grid grid-cols-2 gap-3">
	<div class="text-sm">
		<label for="reader-line-spacing" class="text-soft">Line spacing</label>
		<select
			id="reader-line-spacing"
			class="field mt-1 w-full"
			value={settings.spacing}
			onchange={(e) => settings.set('spacing', e.currentTarget.value as Spacing)}
		>
			{#each Object.entries(SPACINGS) as [value, { label }] (value)}
				<option {value}>{label}</option>
			{/each}
		</select>
	</div>
	<div class="text-sm">
		<label for="reader-margins" class="text-soft">Margins</label>
		<select
			id="reader-margins"
			class="field mt-1 w-full"
			value={settings.margins}
			onchange={(e) => settings.set('margins', e.currentTarget.value as Margins)}
		>
			{#each Object.entries(MARGINS) as [value, label] (value)}
				<option {value}>{label}</option>
			{/each}
		</select>
	</div>
</div>

<div class="mt-4 block text-sm">
	<label for="reader-font" class="text-soft">Font</label>
	<select
		id="reader-font"
		class="field mt-1 w-full"
		value={chosen}
		onchange={(e) => settings.set('font', e.currentTarget.value)}
	>
		{#each Object.entries(FAMILIES) as [value, { label }] (value)}
			<option {value}>{label}</option>
		{/each}
		{#if fonts.list.length > 0}
			<optgroup label="Your fonts">
				{#each fonts.list as font (font.id)}
					<option value={ownChoice(font.id)}>{font.name}</option>
				{/each}
			</optgroup>
		{/if}
	</select>
</div>

{#if fonts.problem}
	<div class="mt-2"><Notice>{fonts.problem}</Notice></div>
{/if}
<p class="sr-only" role="status">{said}</p>

{#if fonts.offline}
	<p class="mt-2 text-sm text-soft">
		You're offline. Fonts can be added and removed once you're back.
	</p>
{:else}
	<label class="mt-3 block text-sm text-soft">
		Add a font (TTF, OTF, WOFF or WOFF2, up to 5 MB)
		<input
			bind:this={add}
			type="file"
			class="mt-1 block w-full text-sm"
			accept=".ttf,.otf,.woff,.woff2"
			disabled={fonts.busy}
			onchange={(e) => void upload(e.currentTarget)}
		/>
	</label>
	{#if fonts.list.length > 0}
		<ul class="mt-3" aria-label="Your fonts">
			{#each fonts.list as font (font.id)}
				<li class="flex items-center gap-2">
					<span class="min-w-0 flex-1 truncate">{font.name}</span>
					<button
						class="tool"
						onclick={() => void remove(font.id)}
						aria-label="Remove the font {font.name}"
					>
						<X size={18} />
					</button>
				</li>
			{/each}
		</ul>
	{/if}
{/if}
