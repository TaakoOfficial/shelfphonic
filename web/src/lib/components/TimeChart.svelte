<script lang="ts">
	/** Time listened per period, as bars with the same figures in a table beneath. */
	import { duration } from '#lib/format.ts';
	import { label, type Period, type Unit } from '#lib/statistics.ts';

	let { periods, unit }: { periods: Period[]; unit: Unit } = $props();

	const HOUR = 3_600_000;
	/** A round number at or above the tallest bar. */
	const top = $derived.by(() => {
		const tallest = Math.max(...periods.map((p) => p.ms));
		const steps = [1 / 6, 1 / 3, 0.5, 1, 2, 3, 4, 6, 8, 10, 12, 16, 20, 24, 30, 40, 50];
		for (let scale = 1; ; scale *= 100) {
			const step = steps.find((s) => s * scale * HOUR >= tallest);
			if (step) return step * scale * HOUR;
		}
	});
	const names: Record<Unit, string> = { day: 'Day', week: 'Week', month: 'Month' };
</script>

<figure>
	<!-- The table below says the same to those who can't see or point at the bars. -->
	<div class="plot" aria-hidden="true">
		<span class="scale top-0">{duration(top)}</span>
		<span class="scale top-1/2">{duration(top / 2)}</span>
		<div class="bars">
			{#each periods as period (period.start)}
				<div class="slot">
					<div class="bar" style:height="{(period.ms / top) * 100}%"></div>
					<span class="tip">
						<strong>{period.ms > 0 ? duration(period.ms) : 'Nothing'}</strong>
						{label(period.start, unit, true)}
					</span>
				</div>
			{/each}
		</div>
	</div>
	<div class="axis" aria-hidden="true">
		<span>{label(periods[0]?.start ?? '', unit)}</span>
		<span>{label(periods.at(-1)?.start ?? '', unit)}</span>
	</div>
	<details class="mt-3">
		<summary class="link cursor-pointer text-sm">Show as a table</summary>
		<table class="mt-2 w-full max-w-sm text-sm">
			<caption class="sr-only">Time listened by {names[unit].toLowerCase()}</caption>
			<thead>
				<tr class="border-b border-line text-left">
					<th scope="col" class="py-1 font-medium">{names[unit]}</th>
					<th scope="col" class="py-1 text-right font-medium">Listened</th>
				</tr>
			</thead>
			<tbody>
				{#each periods as period (period.start)}
					<tr class="border-b border-line">
						<th scope="row" class="py-1 text-left font-normal">
							{label(period.start, unit, true)}
						</th>
						<td class="py-1 text-right tabular-nums">
							{period.ms > 0 ? duration(period.ms) : 'Nothing'}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</details>
</figure>

<style>
	.plot {
		position: relative;
		height: 12rem;
		margin-top: 0.75rem;
		border-bottom: 1px solid var(--line);
		padding-left: 4.5rem;
	}
	.scale {
		position: absolute;
		right: 0;
		left: 0;
		border-top: 1px solid var(--line);
		color: var(--soft);
		font-size: 0.75rem;
	}
	.bars {
		position: relative;
		display: flex;
		height: 100%;
		gap: 2px;
	}
	.slot {
		position: relative;
		display: flex;
		flex: 1;
		align-items: flex-end;
		justify-content: center;
	}
	.bar {
		width: min(100%, 1.5rem);
		border-radius: 4px 4px 0 0;
		background: var(--accent);
	}
	.tip {
		display: none;
		position: absolute;
		z-index: 1;
		bottom: 100%;
		width: max-content;
		flex-direction: column;
		border: 1px solid var(--line);
		border-radius: 0.5rem;
		background: var(--raised);
		padding: 0.25rem 0.625rem;
		font-size: 0.8125rem;
	}
	.slot:hover .tip {
		display: flex;
	}
	.slot:hover {
		background: color-mix(in srgb, var(--soft) 10%, transparent);
	}
	/* Keeps the outermost tips on the screen. */
	.slot:nth-child(-n + 2) .tip {
		left: 0;
	}
	.slot:nth-last-child(-n + 2) .tip {
		right: 0;
	}
	.axis {
		display: flex;
		justify-content: space-between;
		padding: 0.25rem 0 0 4.5rem;
		color: var(--soft);
		font-size: 0.75rem;
	}
</style>
