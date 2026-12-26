<script lang="ts">
	/** The conditions of a smart collection, or of one group in it. */
	import { X } from '@lucide/svelte';
	import { CHOICES, condition, FIELDS, operators, type Condition, type Field } from '#lib/smart.ts';

	interface Props {
		conditions: Condition[];
		/** Ids of the lists of suggested names, by field. */
		lists: Partial<Record<Field, string>>;
		/** Names the rows apart from those of other groups. */
		group: string;
	}
	let { conditions = $bindable(), lists, group }: Props = $props();

	// Changed in place, so that the row, and the keyboard's place in it, stays.
	function setField(row: Condition, field: string) {
		Object.assign(row, condition(field as Field));
	}
	/** The value a new comparison expects may be of another kind. */
	function setOp(row: Condition, op: Condition['op']) {
		if (row.field === 'added' && (op === 'within_days') !== (row.op === 'within_days'))
			row.value = '';
		row.op = op;
	}
	const inputType = (row: Condition) => {
		if (row.field === 'year' || row.op === 'within_days') return 'number';
		return row.field === 'added' ? 'date' : 'text';
	};
</script>

<ul class="flex flex-col gap-3">
	{#each conditions as row, i (row)}
		{const name = $derived(`${group}, condition ${i + 1}`)}
		<li class="flex flex-wrap items-start gap-2">
			<select
				class="field w-auto"
				aria-label="Detail, {name}"
				value={row.field}
				onchange={(e) => setField(row, e.currentTarget.value)}
			>
				{#each Object.entries(FIELDS) as [value, text] (value)}
					<option {value}>{text}</option>
				{/each}
			</select>
			<select
				class="field w-auto"
				aria-label="Comparison, {name}"
				value={row.op}
				onchange={(e) => setOp(row, e.currentTarget.value as Condition['op'])}
			>
				{#each operators(row.field) as [value, text] (value)}
					<option {value}>{text}</option>
				{/each}
			</select>
			<div class="min-w-40 flex-1">
				{#if CHOICES[row.field]}
					<select class="field" aria-label="Value, {name}" bind:value={row.value}>
						{#each CHOICES[row.field] ?? [] as [value, text] (value)}
							<option {value}>{text}</option>
						{/each}
					</select>
				{:else}
					<!-- Not bind:value: a number input would give a number, and rules hold text. -->
					<input
						class="field"
						type={inputType(row)}
						aria-label="Value, {name}"
						list={lists[row.field]}
						maxlength="200"
						required
						value={row.value}
						oninput={(e) => (row.value = e.currentTarget.value)}
					/>
				{/if}
			</div>
			<button
				type="button"
				class="button"
				aria-label="Remove {name}"
				onclick={() => conditions.splice(i, 1)}
			>
				<X size={16} aria-hidden="true" />
			</button>
		</li>
	{/each}
</ul>
<button type="button" class="button mt-3" onclick={() => conditions.push(condition())}>
	Add a condition <span class="sr-only">to {group}</span>
</button>
