<script lang="ts">
	import { Download, Pencil } from '@lucide/svelte';
	import type { Edition } from '#lib/api/client.ts';
	import Cover from '#lib/components/Cover.svelte';
	import { bytes, count, duration, names, timestamp } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data } = $props();
	const work = $derived(data.work);
	const square = $derived(!work.cover && work.kinds.includes('audiobook'));

	function heading(edition: Edition): string {
		if (edition.kind === 'audiobook') return 'Audiobook';
		const format = edition.files[0]?.format.toUpperCase();
		return format ? `${format} ebook` : 'Ebook';
	}

	function facts(edition: Edition): [string, string][] {
		const language = edition.language;
		return (
			[
				['Length', edition.duration_ms && duration(edition.duration_ms)],
				['Size', bytes(edition.size)],
				['Publisher', edition.publisher],
				['Published', edition.published_year?.toString()],
				['Language', language && languageName(language)],
				['ISBN', edition.isbn],
				['ASIN', edition.asin]
			] as [string, string | null | undefined][]
		).filter((fact): fact is [string, string] => Boolean(fact[1]));
	}

	function languageName(code: string): string {
		try {
			return new Intl.DisplayNames(undefined, { type: 'language' }).of(code) ?? code;
		} catch {
			return code;
		}
	}
</script>

<svelte:head><title>{work.title} – Shelfphonic</title></svelte:head>

<article class="grid gap-x-12 gap-y-8 md:grid-cols-[minmax(12rem,19rem)_minmax(0,1fr)]">
	<div class="max-md:max-w-60">
		<div
			class="text-xl"
			style:aspect-ratio={work.cover
				? `${work.cover.width} / ${work.cover.height}`
				: square
					? '1'
					: '2 / 3'}
		>
			<Cover
				id={work.id}
				title={work.title}
				author={names(work.authors)}
				cover={work.cover}
				large
			/>
		</div>
	</div>

	<div class="min-w-0">
		<h1 class="font-serif text-3xl leading-tight font-semibold sm:text-4xl">{work.title}</h1>
		{#if work.subtitle}<p class="mt-2 font-serif text-xl text-soft">{work.subtitle}</p>{/if}
		{#if work.authors.length > 0}
			<p class="mt-4 text-lg">
				by
				{#each work.authors as author, i (author.id)}{i > 0 ? ', ' : ''}<a
						class="link"
						href="/library?author={author.id}"
					>
						{author.name}
					</a>{/each}
			</p>
		{/if}
		{#each work.series as series (series.id)}
			<p class="mt-1">
				{series.sequence ? `Book ${series.sequence} of` : 'Part of'}
				<a class="link" href="/library?series={series.id}">{series.name}</a>
			</p>
		{/each}
		{#if work.published_year}<p class="mt-1 text-soft">
				First published {work.published_year}
			</p>{/if}

		{#if session.user?.can_edit}
			<a class="button mt-5" href="/book/{work.id}/edit">
				<Pencil size={16} aria-hidden="true" />Edit details
			</a>
		{/if}

		{#if work.description}
			<p class="mt-7 max-w-[68ch] font-serif leading-relaxed whitespace-pre-line">
				{work.description}
			</p>
		{/if}
		{#if work.genres.length > 0}
			<ul class="mt-6 flex flex-wrap gap-x-5 gap-y-1" aria-label="Genres">
				{#each work.genres as genre (genre.id)}
					<li><a class="link" href="/library?genre={genre.id}">{genre.name}</a></li>
				{/each}
			</ul>
		{/if}

		{#each work.editions as edition (edition.id)}
			<section class="mt-10 border-t border-line pt-6" aria-labelledby="edition-{edition.id}">
				<h2 id="edition-{edition.id}" class="title-section">{heading(edition)}</h2>
				{#if edition.narrators.length > 0}
					<p class="mt-1">
						Narrated by
						{#each edition.narrators as person, i (person.id)}{i > 0 ? ', ' : ''}<a
								class="link"
								href="/library?narrator={person.id}"
							>
								{person.name}
							</a>{/each}
					</p>
				{/if}
				{#if edition.status === 'missing'}
					<p class="mt-2 text-warn">
						These files are no longer where they were. The book returns by itself if they do.
					</p>
				{/if}
				<dl class="mt-4 flex flex-wrap gap-x-10 gap-y-3">
					{#each facts(edition) as [name, value] (name)}
						<div>
							<dt class="text-sm text-soft">{name}</dt>
							<dd>{value}</dd>
						</div>
					{/each}
				</dl>

				{#if edition.chapters.length > 0}
					<details class="mt-5">
						<summary class="cursor-pointer py-2 font-medium">
							{count(edition.chapters.length, 'chapter')}
						</summary>
						<ol class="mt-1 max-w-2xl">
							{#each edition.chapters as chapter, i (i)}
								<li class="flex justify-between gap-4 border-b border-line py-2">
									<span>{chapter.title}</span>
									<span class="text-soft tabular-nums">
										{timestamp(chapter.end_ms - chapter.start_ms)}
									</span>
								</li>
							{/each}
						</ol>
					</details>
				{/if}

				<details class="mt-2" open={edition.files.length === 1}>
					<summary class="cursor-pointer py-2 font-medium">
						{count(edition.files.length, 'file')}
					</summary>
					<ul class="mt-1 max-w-2xl">
						{#each edition.files as file (file.id)}
							<li class="flex items-center justify-between gap-4 border-b border-line py-2">
								<span class="min-w-0">
									<span class="break-words">{file.name}</span>
									{#if file.error}
										<span class="block text-sm text-warn">Couldn't be read: {file.error}</span>
									{/if}
								</span>
								<span class="flex shrink-0 items-center gap-2 text-soft tabular-nums">
									{bytes(file.size)}
									{#if session.user?.can_download && edition.status === 'present'}
										<a
											href="/api/v1/files/{file.id}/content"
											download={file.name}
											class="grid size-11 place-items-center hover:text-ink"
											aria-label="Download {file.name}"
										>
											<Download size={18} />
										</a>
									{/if}
								</span>
							</li>
						{/each}
					</ul>
				</details>
			</section>
		{/each}
	</div>
</article>
