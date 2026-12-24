<script lang="ts">
	import type { NoteBlock } from '#lib/api/client.ts';

	/** Show notes, which the server has reduced to text and web links. */
	let { blocks }: { blocks: NoteBlock[] } = $props();

	/** Neighbouring list items share a list. */
	const groups = $derived(
		blocks.reduce<{ list: boolean; blocks: NoteBlock[] }[]>((groups, block) => {
			const list = block.kind === 'item';
			const last = groups.at(-1);
			if (list && last?.list) last.blocks.push(block);
			else groups.push({ list, blocks: [block] });
			return groups;
		}, [])
	);
</script>

{#snippet runs(block: NoteBlock)}
	{#each block.runs as run, i (i)}
		{#if run.href}
			<a class="link" href={run.href} target="_blank" rel="noopener noreferrer nofollow">
				{run.text}
			</a>
		{:else}{run.text}{/if}
	{/each}
{/snippet}

<div class="flex max-w-prose flex-col gap-2 break-words">
	{#each groups as group, i (i)}
		{#if group.list}
			<ul class="list-disc pl-5">
				{#each group.blocks as block, j (j)}
					<li>{@render runs(block)}</li>
				{/each}
			</ul>
		{:else}
			{#each group.blocks as block, j (j)}
				<p class={{ 'font-semibold': block.kind === 'heading' }}>{@render runs(block)}</p>
			{/each}
		{/if}
	{/each}
</div>
