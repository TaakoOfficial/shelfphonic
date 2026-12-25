<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import {
		BookOpen,
		Download,
		ListMinus,
		ListPlus,
		Pause,
		Pencil,
		Play,
		Wrench
	} from '@lucide/svelte';
	import { invalidateAll } from '$app/navigation';
	import { api, ok, type Edition } from '#lib/api/client.ts';
	import AddToList from '#lib/components/AddToList.svelte';
	import Cover from '#lib/components/Cover.svelte';
	import KeepButton from '#lib/components/KeepButton.svelte';
	import SendToReader from '#lib/components/SendToReader.svelte';
	import { ageLabel, bytes, count, duration, fraction, names, timestamp } from '#lib/format.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { player, tracksOf } from '#lib/player.svelte.ts';
	import { queue } from '#lib/queue.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	let { data } = $props();
	const work = $derived(data.work);
	const square = $derived(!work.cover && work.kinds.includes('audiobook'));

	const task = new Task();
	const canListen = (edition: Edition) =>
		edition.kind === 'audiobook' &&
		edition.status === 'present' &&
		tracksOf(edition.files).length > 0;
	/** What the player knows is newer than what this page loaded. */
	const progressOf = (edition: Edition) =>
		player.edition?.id === edition.id
			? {
					position_ms: player.position,
					finished: player.position >= player.duration,
					duration_ms: edition.duration_ms
				}
			: edition.progress && { ...edition.progress, duration_ms: edition.duration_ms };

	const canRead = (edition: Edition) =>
		edition.kind === 'ebook' &&
		edition.status === 'present' &&
		['epub', 'kepub', 'mobi', 'azw3', 'fb2', 'fbz', 'pdf', 'cbz', 'cbr', 'cb7'].includes(
			edition.files[0]?.format ?? ''
		);
	const markRead = (edition: Edition, finished: boolean) =>
		task.run(async () => {
			const params = { path: { id: edition.id } };
			if (finished) {
				const location = edition.reading?.location ?? '';
				const body = { location, fraction: 1, finished };
				await ok(api.PUT('/api/v1/editions/{id}/reading', { params, body }));
			} else await ok(api.DELETE('/api/v1/editions/{id}/reading', { params }));
			await invalidateAll();
		});

	function listen(edition: Edition) {
		if (player.edition?.id === edition.id) player.toggle();
		else void player.open(work.id, edition.id);
	}
	/** Who reads it, or else who wrote it. */
	const byOf = (edition: Edition) =>
		names(
			edition.kind === 'audiobook' && edition.narrators.length ? edition.narrators : work.authors
		);
	let full = $state(false);
	function enqueue(edition: Edition) {
		if (queue.has(edition.id)) return queue.remove(edition.id);
		full = !queue.add({
			kind: 'audiobook',
			id: edition.id,
			page: work.id,
			title: work.title,
			by: byOf(edition)
		});
	}
	function listenFrom(edition: Edition, position: number) {
		if (player.edition?.id !== edition.id) return void player.open(work.id, edition.id, position);
		player.seek(position);
		if (!player.playing) player.play();
	}
	const mark = (edition: Edition, finished: boolean) =>
		task.run(async () => {
			if (player.edition?.id === edition.id) player.close();
			const params = { path: { id: edition.id } };
			if (finished) {
				const body = { position_ms: edition.duration_ms ?? 0, finished };
				await ok(api.PUT('/api/v1/editions/{id}/progress', { params, body }));
			} else await ok(api.DELETE('/api/v1/editions/{id}/progress', { params }));
			await invalidateAll();
		});

	function heading(edition: Edition): string {
		if (edition.kind === 'audiobook') return 'Audiobook';
		const format = edition.files[0]?.format.toUpperCase();
		if (format === 'CBZ' || format === 'CBR' || format === 'CB7') return `${format} comic`;
		return format ? `${format} ebook` : 'Ebook';
	}

	function facts(edition: Edition): [string, string][] {
		const language = edition.language;
		return (
			[
				['Length', edition.duration_ms && duration(edition.duration_ms)],
				['Pages', edition.page_count?.toString()],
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

<svelte:head><title>{work.title} – {instance.name}</title></svelte:head>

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
		{#if work.age_rating != null}<p class="mt-1 text-soft">
				Age rating: {ageLabel(work.age_rating).toLowerCase()}
			</p>{/if}

		<div class="mt-5 flex flex-wrap gap-3">
			{#key work.id}<AddToList {work} />{/key}
			{#if session.user?.can_edit}
				<a class="button" href="/book/{work.id}/edit">
					<Pencil size={16} aria-hidden="true" />Edit details
				</a>
			{/if}
		</div>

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
				{#if canListen(edition)}
					{const progress = $derived(progressOf(edition))}
					{const playing = $derived(player.playing && player.edition?.id === edition.id)}
					{#if progress}
						<div class="mt-4 max-w-md">
							<div class="progress-line">
								<span style:width="{fraction(progress) * 100}%"></span>
							</div>
							<p class="mt-1.5 text-sm text-soft">
								{progress.finished
									? 'Finished'
									: `${duration((edition.duration_ms ?? 0) - progress.position_ms)} left`}
							</p>
						</div>
					{/if}
					<div class="mt-4 flex flex-wrap gap-3">
						<button class="button button-main" onclick={() => listen(edition)}>
							{#if playing}
								<Pause size={16} fill="currentColor" aria-hidden="true" />Pause
							{:else}
								<Play size={16} fill="currentColor" aria-hidden="true" />
								{!progress ? 'Listen' : progress.finished ? 'Listen again' : 'Continue'}
							{/if}
						</button>
						<button class="button" onclick={() => enqueue(edition)}>
							{#if queue.has(edition.id)}
								<ListMinus size={16} aria-hidden="true" />Remove from queue
							{:else}
								<ListPlus size={16} aria-hidden="true" />Add to queue
							{/if}
						</button>
						{#if !progress?.finished}
							<button class="button" onclick={() => mark(edition, true)} disabled={task.busy}>
								Mark as finished
							</button>
						{/if}
						{#if progress}
							<button class="button" onclick={() => mark(edition, false)} disabled={task.busy}>
								Mark as not started
							</button>
						{/if}
					</div>
					{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
					{#if full}<div class="mt-3"><Notice>The play queue is full.</Notice></div>{/if}
				{/if}
				{#if canRead(edition)}
					{const place = $derived(edition.reading)}
					{#if place}
						<div class="mt-4 max-w-md">
							<div class="progress-line">
								<span style:width="{(place.finished ? 1 : place.fraction) * 100}%"></span>
							</div>
							<p class="mt-1.5 text-sm text-soft">
								{place.finished ? 'Finished' : `${Math.round(place.fraction * 100)}% read`}
							</p>
						</div>
					{/if}
					<div class="mt-4 flex flex-wrap gap-3">
						<a class="button button-main" href="/book/{work.id}/read/{edition.id}">
							<BookOpen size={16} aria-hidden="true" />
							{!place ? 'Read' : place.finished ? 'Read again' : 'Continue reading'}
						</a>
						{#if !place?.finished}
							<button class="button" onclick={() => markRead(edition, true)} disabled={task.busy}>
								Mark as read
							</button>
						{/if}
						{#if place}
							<button class="button" onclick={() => markRead(edition, false)} disabled={task.busy}>
								Mark as unread
							</button>
						{/if}
					</div>
					{#if task.error}<div class="mt-3"><Notice>{task.error}</Notice></div>{/if}
				{:else if edition.kind === 'ebook' && edition.status === 'present'}
					<p class="mt-2 text-soft">
						This format can't be opened in the browser. Download it to read it in another app.
					</p>
				{/if}
				{#if canListen(edition) || canRead(edition)}
					<div class="mt-4">
						<KeepButton
							wanted={{
								kind: edition.kind === 'ebook' ? 'ebook' : 'audiobook',
								id: edition.id,
								page: work.id,
								title: work.title,
								by: byOf(edition)
							}}
						/>
					</div>
				{/if}
				{#if edition.kind === 'ebook' && edition.status === 'present' && edition.files.length === 1 && session.user?.can_download}
					<SendToReader {edition} />
				{/if}
				{#if edition.kind === 'audiobook' && session.user?.can_edit}
					<a class="button mt-4" href="/book/{work.id}/audio/{edition.id}">
						<Wrench size={16} aria-hidden="true" />Audiobook tools
					</a>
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
									{#if canListen(edition)}
										<button
											class="link text-left"
											onclick={() => listenFrom(edition, chapter.start_ms)}
										>
											{chapter.title}
										</button>
									{:else}
										<span>{chapter.title}</span>
									{/if}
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
					{#if edition.files.length > 1 && session.user?.can_download && edition.status === 'present'}
						<a class="button mt-1" href="/api/v1/editions/{edition.id}/download" download>
							<Download size={16} aria-hidden="true" />Download all as one ZIP
						</a>
					{/if}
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
