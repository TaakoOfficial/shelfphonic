<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import Goals from '#lib/components/Goals.svelte';
	import Ranking from '#lib/components/Ranking.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import TimeChart from '#lib/components/TimeChart.svelte';
	import { count, duration } from '#lib/format.ts';
	import { booksInYear } from '#lib/goals.ts';
	import { periods, type Unit } from '#lib/statistics.ts';

	let { data } = $props();
	const stats = $derived(data.statistics);
	let unit = $state<Unit>('day');
	const shown = $derived(periods(stats.days, data.today, unit));
	const shownTotal = $derived(shown.reduce((sum, p) => sum + p.ms, 0));
	const total = $derived(stats.days.reduce((sum, d) => sum + d.listened_ms, 0));
	const read = $derived(stats.read_days.reduce((sum, d) => sum + d.read_ms, 0));
	const thisYear = $derived(booksInYear(stats.finished_at, data.today));

	const tiles = $derived([
		{
			name: 'Time listened',
			value: total > 0 ? duration(total) : 'None yet',
			note: count(stats.days.length, 'day')
		},
		{
			name: 'Time read',
			value: read > 0 ? duration(read) : 'None yet',
			note: count(stats.read_days.length, 'day')
		},
		{
			name: 'Current streak',
			value: count(stats.streaks.current, 'day'),
			note: 'Days in a row with a minute of listening'
		},
		{ name: 'Longest streak', value: count(stats.streaks.longest, 'day'), note: 'So far' },
		{
			name: 'Books finished',
			value: stats.finished_at.length.toLocaleString(),
			note: `${thisYear.toLocaleString()} this year`
		}
	]);
	const units: { value: Unit; label: string; span: string }[] = [
		{ value: 'day', label: 'Days', span: 'the last 14 days' },
		{ value: 'week', label: 'Weeks', span: 'the last 12 weeks' },
		{ value: 'month', label: 'Months', span: 'the last 12 months' }
	];
	const span = $derived(units.find((u) => u.value === unit)?.span);
</script>

<svelte:head><title>Statistics – {instance.name}</title></svelte:head>

<h1 class="title-page">Statistics</h1>
<p class="mt-1 text-soft">
	Only yours. Listening counts audiobooks played here or in apps; reading counts books read here.
</p>

<Goals
	goals={data.goals}
	days={stats.days}
	readDays={stats.read_days}
	finishedAt={stats.finished_at}
	today={data.today}
/>

{#if stats.days.length === 0 && stats.finished_at.length === 0 && stats.read_days.length === 0}
	<p class="mt-8 max-w-lg">
		Nothing to show yet. Listen to an audiobook or finish a book, and your numbers appear here.
	</p>
	<a class="button mt-4" href="/library">Choose a book</a>
{:else}
	<dl class="mt-6 grid grid-cols-2 gap-3 lg:grid-cols-5">
		{#each tiles as tile (tile.name)}
			<div class="panel p-4">
				<dt class="text-sm text-soft">{tile.name}</dt>
				<dd class="mt-1 text-2xl font-semibold">{tile.value}</dd>
				<dd class="text-sm text-soft">{tile.note}</dd>
			</div>
		{/each}
	</dl>

	<section class="panel mt-4 p-4 sm:p-5" aria-labelledby="time-heading">
		<div class="flex flex-wrap items-center justify-between gap-3">
			<h2 id="time-heading" class="title-section">Time listened</h2>
			<fieldset class="flex gap-2">
				<legend class="sr-only">Group by</legend>
				{#each units as choice (choice.value)}
					<label
						class={[
							'button cursor-pointer has-focus-visible:outline-2 has-focus-visible:outline-accent',
							unit === choice.value && 'button-main'
						]}
					>
						<input type="radio" class="sr-only" bind:group={unit} value={choice.value} />
						{choice.label}
					</label>
				{/each}
			</fieldset>
		</div>
		<p class="mt-2 text-soft" role="status">
			Listened in {span}: {shownTotal > 0 ? duration(shownTotal) : 'nothing'}.
		</p>
		{#if shownTotal > 0}
			<TimeChart periods={shown} {unit} />
		{/if}
	</section>

	<div class="mt-4 grid gap-4 lg:grid-cols-2">
		<Ranking
			title="Top authors"
			people={stats.authors}
			filter="author"
			empty="Appears once you have listened to an audiobook with a named author."
		/>
		<Ranking
			title="Top narrators"
			people={stats.narrators}
			filter="narrator"
			empty="Appears once you have listened to an audiobook with a named narrator."
		/>
	</div>

	<section class="mt-8" aria-labelledby="finished-heading">
		<h2 id="finished-heading" class="title-section">Recently finished</h2>
		{#if stats.finished.length === 0}
			<p class="mt-2 text-soft">No finished books yet.</p>
		{:else}
			<div class="mt-3">
				<Shelf works={stats.finished.map((f) => f.work)} label="Recently finished" />
			</div>
		{/if}
	</section>
{/if}
