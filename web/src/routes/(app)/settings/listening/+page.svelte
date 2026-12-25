<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import Cover from '#lib/components/Cover.svelte';
	import { device, duration, localDay, names } from '#lib/format.ts';

	let { data } = $props();

	/** The day this many days before today, here. */
	const ago = (days: number) => {
		const now = new Date();
		return localDay(new Date(now.getFullYear(), now.getMonth(), now.getDate() - days));
	};
	const since = (day: string) =>
		data.history.days.filter((d) => d.day >= day).reduce((sum, d) => sum + d.listened_ms, 0);
	const totals = $derived(
		[
			{ label: 'Today', ms: since(ago(0)) },
			{ label: 'Last 7 days', ms: since(ago(6)) },
			{ label: 'All time', ms: since('') }
		].map((t) => ({ ...t, text: t.ms > 0 ? duration(t.ms) : 'Nothing' }))
	);

	const groups = $derived(
		[...Map.groupBy(data.history.sessions, (s) => s.day)].map(([day, sessions]) => ({
			day,
			sessions,
			total: data.history.days.find((d) => d.day === day)?.listened_ms ?? 0
		}))
	);

	function dayName(day: string): string {
		if (day === ago(0)) return 'Today';
		if (day === ago(1)) return 'Yesterday';
		// Noon, so that no time zone moves it to another day.
		return new Date(`${day}T12:00`).toLocaleDateString(undefined, {
			weekday: 'long',
			year: 'numeric',
			month: 'long',
			day: 'numeric'
		});
	}

	const where = (client: string, agent: string) =>
		client === 'Shelfphonic web'
			? device(agent)
			: [client, agent].filter(Boolean).join(' on ') || 'An app';
</script>

<svelte:head><title>Listening history – {instance.name}</title></svelte:head>
<h1 class="title-page">Listening history</h1>

{#if data.history.days.length === 0}
	<p class="mt-4 max-w-lg text-soft">
		Nothing yet. What you listen to here or in an app shows up on this page. Only you can see it.
	</p>
{:else}
	<dl class="mt-5 flex flex-wrap gap-x-12 gap-y-3">
		{#each totals as total (total.label)}
			<div>
				<dt class="text-sm text-soft">{total.label}</dt>
				<dd class="text-xl font-semibold">{total.text}</dd>
			</div>
		{/each}
	</dl>

	{#each groups as group (group.day)}
		<section class="mt-8" aria-labelledby="day-{group.day}">
			<h2
				id="day-{group.day}"
				class="flex flex-wrap justify-between gap-x-4 border-b border-line pb-2"
			>
				<span class="title-section">{dayName(group.day)}</span>
				<span class="text-soft">{duration(group.total)}</span>
			</h2>
			<ul>
				{#each group.sessions as item (item.id)}
					{const { work, episode } = $derived(item)}
					<li class="border-b border-line">
						<a
							href={work ? `/book/${work.id}` : `/podcasts/${episode?.podcast_id}`}
							class="group flex items-center gap-3 py-3"
						>
							<span class="h-14 w-11 shrink-0 overflow-hidden rounded-[3px] text-[0.4rem]">
								{#if work}
									<Cover
										id={work.id}
										title={work.title}
										author={names(work.authors)}
										cover={work.cover}
									/>
								{:else if episode}
									<Cover
										id={episode.podcast_id}
										title={episode.podcast_title}
										cover={episode.cover_version
											? { version: episode.cover_version, width: 1, height: 1 }
											: null}
										src="/api/v1/podcasts/{episode.podcast_id}/cover?v={episode.cover_version}"
									/>
								{/if}
							</span>
							<span class="min-w-0">
								<span class="font-medium break-words group-hover:underline">
									{work?.title ?? episode?.title}
								</span>
								{#if episode}
									<span class="block text-sm break-words text-soft">{episode.podcast_title}</span>
								{/if}
								<span class="block text-sm break-words text-soft">
									{duration(item.listened_ms)}, {where(item.client, item.device)}
								</span>
							</span>
						</a>
					</li>
				{/each}
			</ul>
		</section>
	{/each}

	{#if data.page > 0 || data.history.more}
		<nav aria-label="Pages" class="mt-6 flex justify-between gap-3">
			{#if data.page > 0}<a class="button" href="?page={data.page - 1}">Newer</a>{/if}
			{#if data.history.more}
				<a class="button ml-auto" href="?page={data.page + 1}">Older</a>
			{/if}
		</nav>
	{/if}
{/if}
