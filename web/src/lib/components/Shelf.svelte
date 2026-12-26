<script lang="ts">
	import type { WorkSummary } from '#lib/api/client.ts';
	import { fraction, names } from '#lib/format.ts';
	import { BookOpen, Headphones } from '@lucide/svelte';
	import type { SvelteSet } from 'svelte/reactivity';
	import Cover from './Cover.svelte';

	interface Props {
		works: WorkSummary[];
		/** Shows each book's place in this series. */
		seriesId?: string | null;
		/** One row that scrolls sideways, instead of as many rows as needed. */
		single?: boolean;
		label: string;
		/** When given, each book can be picked. */
		picked?: SvelteSet<string>;
		/** A line under a book, by its id, such as why it is suggested. */
		notes?: Record<string, string>;
		/** When given, each book can be turned down. */
		dismiss?: (work: WorkSummary) => void;
	}
	let { works, seriesId = null, single = false, label, picked, notes, dismiss }: Props = $props();

	function pick(id: string, on: boolean) {
		if (on) picked?.add(id);
		else picked?.delete(id);
	}

	/** Real proportions, within reason: a panorama must not take the whole shelf. */
	function ratio(work: WorkSummary): number {
		const natural = work.cover
			? work.cover.width / work.cover.height
			: work.kinds.includes('audiobook')
				? 1
				: 2 / 3;
		return Math.min(Math.max(natural, 0.6), 1.15);
	}

	function place(work: WorkSummary): string | null {
		const entry = work.series.find((s) => s.id === seriesId);
		return entry?.sequence ? `Book ${entry.sequence}` : null;
	}
</script>

<ul class={['shelf', { single }]} aria-label={label}>
	{#each works as work (work.id)}
		<li style:--ratio={ratio(work)}>
			{#if picked}
				<label class="flex min-h-11 items-center gap-2 text-sm font-medium">
					<input
						type="checkbox"
						class="size-4"
						checked={picked.has(work.id)}
						onchange={(e) => pick(work.id, e.currentTarget.checked)}
					/>
					Pick <span class="sr-only">{work.title}</span>
				</label>
			{/if}
			<a href="/book/{work.id}" class="book">
				<span class={['stand', { absent: !work.available }]}>
					<Cover id={work.id} title={work.title} author={names(work.authors)} cover={work.cover} />
					<span class="tag left-1.5">
						{#each work.kinds as kind (kind)}
							{#if kind === 'audiobook'}
								<Headphones size={13} role="img" aria-label="Audiobook" />
							{:else}
								<BookOpen size={13} role="img" aria-label="Ebook" />
							{/if}
						{/each}
					</span>
					{#if work.progress}
						<span class="heard" aria-hidden="true">
							<span style:width="{fraction(work.progress) * 100}%"></span>
						</span>
					{/if}
					{#if work.series[0]?.sequence}
						<span class="tag right-1.5" aria-hidden="true">#{work.series[0].sequence}</span>
					{/if}
				</span>
				<span class="caption">
					<span class="line-clamp-2 text-[0.9375rem] leading-snug font-medium">{work.title}</span>
					{#if work.authors.length > 0}
						<span class="line-clamp-1 text-sm text-soft">{names(work.authors)}</span>
					{/if}
					{#if notes?.[work.id]}
						<span class="line-clamp-3 text-sm break-words text-soft">{notes[work.id]}</span>
					{/if}
					{#if place(work)}
						<span class="text-sm text-soft">{place(work)}</span>
					{/if}
					{#if work.progress}
						<span class="text-sm text-soft">
							{work.progress.finished
								? 'Finished'
								: `${Math.round(fraction(work.progress) * 100)}% ${work.progress.fraction == null ? 'heard' : 'read'}`}
						</span>
					{/if}
					{#if !work.available}
						<span class="text-sm text-warn">Files missing</span>
					{/if}
				</span>
			</a>
			{#if dismiss}
				<button class="button small mt-1.5 min-h-11" onclick={() => dismiss(work)}>
					Not interested <span class="sr-only">in {work.title}</span>
				</button>
			{/if}
		</li>
	{/each}
</ul>

<style>
	.shelf {
		--stand: clamp(9.5rem, 7.5rem + 6vw, 13rem);
		display: flex;
		flex-wrap: wrap;
		gap: 1.5rem clamp(0.75rem, 1.5vw, 1.25rem);
	}
	.single {
		--stand: clamp(8.5rem, 7rem + 5vw, 11.5rem);
		flex-wrap: nowrap;
		overflow-x: auto;
		/* Room for a book to rise, and for its focus ring. */
		margin: -0.5rem;
		padding: 0.5rem;
		scrollbar-width: thin;
		scrollbar-color: var(--line) transparent;
	}
	li {
		flex: none;
		width: calc(var(--stand) * var(--ratio));
	}
	.book {
		display: block;
	}
	.stand {
		position: relative;
		display: block;
		height: var(--stand);
		overflow: hidden;
		border-radius: 0.5rem;
		box-shadow: 0 4px 12px rgb(0 0 0 / 0.28);
		transition: transform 140ms ease-out;
	}
	.book:hover .stand {
		transform: translateY(-4px);
	}
	.absent {
		opacity: 0.45;
	}
	.tag {
		position: absolute;
		bottom: 0.375rem;
		display: flex;
		min-height: 1.375rem;
		align-items: center;
		gap: 0.25rem;
		border-radius: 0.375rem;
		background: rgb(10 12 20 / 0.86);
		padding: 0 0.375rem;
		color: #fff;
		font-size: 0.75rem;
		font-weight: 600;
	}
	.heard {
		position: absolute;
		inset: auto 0 0;
		height: 0.25rem;
		background: rgb(10 12 20 / 0.7);
	}
	.heard > span {
		display: block;
		height: 100%;
		background: #ada1ff;
	}
	.caption {
		display: flex;
		flex-direction: column;
		gap: 0.125rem;
		padding-top: 0.625rem;
	}
</style>
