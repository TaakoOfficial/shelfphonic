<script lang="ts">
	/** Reading and listening goals, and how far along they are. */
	import { untrack } from 'svelte';
	import { api, messageOf, ok, type Goals } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { count } from '#lib/format.ts';
	import {
		asListened,
		booksInYear,
		daysMet,
		goalOf,
		minutesOn,
		readingStreaks
	} from '#lib/goals.ts';

	interface Props {
		goals: Goals;
		days: { day: string; listened_ms: number }[];
		readDays: { day: string; read_ms: number }[];
		finishedAt: number[];
		/** `YYYY-MM-DD`, here. */
		today: string;
	}
	let { goals, days, readDays, finishedAt, today }: Props = $props();

	let saved = $state.raw(untrack(() => goals));
	let books = $state(untrack(() => goals.books_per_year?.toString() ?? ''));
	let minutes = $state(untrack(() => goals.minutes_per_day?.toString() ?? ''));
	let reading = $state(untrack(() => goals.reading_minutes_per_day?.toString() ?? ''));
	let editing = $state(false);
	let busy = $state(false);
	let problem = $state('');
	let said = $state('');

	const year = $derived(today.slice(0, 4));
	const shown = $derived.by(() => {
		const list: { name: string; value: number; target: number; text: string; note: string }[] = [];
		const { books_per_year, minutes_per_day, reading_minutes_per_day } = saved;
		if (books_per_year) {
			const done = booksInYear(finishedAt, today);
			list.push({
				name: `Books in ${year}`,
				value: done,
				target: books_per_year,
				text: `${done.toLocaleString()} of ${count(books_per_year, 'book')}`,
				note:
					done >= books_per_year ? 'Reached.' : `${(books_per_year - done).toLocaleString()} to go.`
			});
		}
		if (minutes_per_day) {
			const done = minutesOn(days, today);
			list.push({
				name: 'Listening today',
				value: done,
				target: minutes_per_day,
				text: `${done.toLocaleString()} of ${count(minutes_per_day, 'minute')}`,
				note: `${done >= minutes_per_day ? 'Reached. ' : ''}Reached on ${daysMet(days, today, minutes_per_day)} of the last 7 days.`
			});
		}
		if (reading_minutes_per_day) {
			const read = asListened(readDays);
			const done = minutesOn(read, today);
			const { current, longest } = readingStreaks(readDays, today, reading_minutes_per_day);
			list.push({
				name: 'Reading today',
				value: done,
				target: reading_minutes_per_day,
				text: `${done.toLocaleString()} of ${count(reading_minutes_per_day, 'minute')}`,
				note: `${done >= reading_minutes_per_day ? 'Reached. ' : ''}Reached on ${daysMet(read, today, reading_minutes_per_day)} of the last 7 days. Streak: ${count(current, 'day')}, longest ${count(longest, 'day')}.`
			});
		}
		return list;
	});

	async function save(event: SubmitEvent) {
		event.preventDefault();
		said = '';
		const books_per_year = goalOf(books, 1000);
		const minutes_per_day = goalOf(minutes, 1440);
		const reading_minutes_per_day = goalOf(reading, 1440);
		if (
			books_per_year === undefined ||
			minutes_per_day === undefined ||
			reading_minutes_per_day === undefined
		) {
			problem = 'Books are a whole number from 1 to 1,000, and minutes from 1 to 1,440.';
			return;
		}
		busy = true;
		problem = '';
		try {
			const body = { books_per_year, minutes_per_day, reading_minutes_per_day };
			saved = await ok(api.PUT('/api/v1/goals', { body }));
			editing = false;
			said = 'Goals saved.';
		} catch (error) {
			problem = messageOf(error);
		} finally {
			busy = false;
		}
	}
</script>

<section class="panel mt-6 p-4 sm:p-5" aria-labelledby="goals-heading">
	<div class="flex flex-wrap items-center justify-between gap-3">
		<h2 id="goals-heading" class="title-section">Goals</h2>
		<button class="button" aria-expanded={editing} onclick={() => (editing = !editing)}>
			{shown.length > 0 ? 'Change goals' : 'Set a goal'}
		</button>
	</div>

	{#if shown.length > 0}
		<ul class="mt-3 grid gap-4 sm:grid-cols-2">
			{#each shown as goal (goal.name)}
				<li>
					<p class="text-sm text-soft">{goal.name}</p>
					<p class="text-xl font-semibold">{goal.text}</p>
					<progress
						class="my-1 h-2 w-full accent-accent"
						aria-label={goal.name}
						max={goal.target}
						value={Math.min(goal.value, goal.target)}
					></progress>
					<p class="text-sm text-soft">{goal.note}</p>
				</li>
			{/each}
		</ul>
	{:else if !editing}
		<p class="mt-2 text-soft">
			Aim for a number of books a year, or some reading or listening each day. Only you see your
			goals.
		</p>
	{/if}
	<p class="sr-only" role="status">{said}</p>

	{#if editing}
		<form class="mt-4 grid max-w-md gap-3" onsubmit={save} novalidate>
			<label class="text-sm text-soft">
				Books a year
				<input class="field mt-1 w-full" inputmode="numeric" bind:value={books} />
			</label>
			<label class="text-sm text-soft">
				Minutes of listening a day
				<input class="field mt-1 w-full" inputmode="numeric" bind:value={minutes} />
			</label>
			<label class="text-sm text-soft">
				Minutes of reading a day
				<input class="field mt-1 w-full" inputmode="numeric" bind:value={reading} />
			</label>
			<p class="text-sm text-soft">
				Leave one empty for no goal. A book counts in the year you first finished it, read or heard.
				Reading counts in this web reader while you turn pages or scroll, not while a book is only
				left open.
			</p>
			{#if problem}<Notice>{problem}</Notice>{/if}
			<button class="button button-main justify-self-start" disabled={busy}>Save goals</button>
		</form>
	{/if}
</section>
