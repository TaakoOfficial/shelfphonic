<script lang="ts">
	import type { HTMLInputAttributes } from 'svelte/elements';
	interface Props extends HTMLInputAttributes {
		label: string;
		hint?: string;
		value?: string;
	}
	let { label, hint, value = $bindable(''), ...rest }: Props = $props();
	const id = $props.id();
</script>

<div class="flex flex-col gap-1.5">
	<label for={id} class="font-medium">{label}</label>
	<input
		{id}
		class="field"
		bind:value
		aria-describedby={hint ? `${id}-hint` : undefined}
		{...rest}
	/>
	{#if hint}<p id="{id}-hint" class="text-sm text-soft">{hint}</p>{/if}
</div>
