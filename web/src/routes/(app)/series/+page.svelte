<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { count } from '#lib/format.ts';
	let { data } = $props();
</script>

<svelte:head><title>Series – {instance.name}</title></svelte:head>
<h1 class="title-page mb-6">Series</h1>

{#if data.series.length === 0}
	<p class="max-w-lg text-soft">
		No series yet. They come from your files' tags and folders, or you can add one while editing a
		book.
	</p>
{:else}
	<ul class="grid grid-cols-[repeat(auto-fill,minmax(min(100%,19rem),1fr))] gap-x-8">
		{#each data.series as series (series.id)}
			<li class="border-b border-line">
				<a href="/library?series={series.id}" class="group flex items-center gap-4 py-4">
					<span class="flex h-20 w-28 shrink-0 items-end gap-1" aria-hidden="true">
						{#each series.covers as { work_id, cover } (work_id)}
							<img
								src="/api/v1/works/{work_id}/cover?size=small&v={cover.version}"
								alt=""
								width={cover.width}
								height={cover.height}
								loading="lazy"
								class="max-h-20 w-auto max-w-[2.1rem] min-w-0 flex-1 rounded-[2px] object-cover first:max-w-14 first:flex-[2]"
							/>
						{/each}
					</span>
					<span>
						<span class="font-serif font-semibold group-hover:underline">{series.name}</span>
						<span class="block text-sm text-soft">{count(series.work_count, 'book')}</span>
					</span>
				</a>
			</li>
		{/each}
	</ul>
{/if}
