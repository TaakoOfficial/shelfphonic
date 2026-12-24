<script lang="ts">
	/** People ordered by time listened. The bars only repeat the figures beside them. */
	import { count, duration } from '#lib/format.ts';

	interface Props {
		title: string;
		people: { id: string; name: string; listened_ms: number; books: number }[];
		/** The library filter that finds their books. */
		filter: 'author' | 'narrator';
		empty: string;
	}
	let { title, people, filter, empty }: Props = $props();
	const most = $derived(people[0]?.listened_ms ?? 1);
	const id = $props.id();
</script>

<section class="panel min-w-0 p-4 sm:p-5" aria-labelledby={id}>
	<h2 {id} class="title-section">{title}</h2>
	{#if people.length === 0}
		<p class="mt-2 text-soft">{empty}</p>
	{:else}
		<ol class="mt-3 flex flex-col gap-3">
			{#each people as person (person.id)}
				<li>
					<div class="flex items-baseline justify-between gap-3">
						<a class="link min-w-0 break-words" href="/library?{filter}={person.id}">
							{person.name}
						</a>
						<span class="shrink-0 text-sm text-soft tabular-nums">
							{duration(person.listened_ms)}, {count(person.books, 'book')}
						</span>
					</div>
					<div class="progress-line mt-1" aria-hidden="true">
						<span style:width="{(person.listened_ms / most) * 100}%"></span>
					</div>
				</li>
			{/each}
		</ol>
	{/if}
</section>
