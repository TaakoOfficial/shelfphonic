<script lang="ts">
	import type { ImportReport, User } from '#lib/api/client.ts';
	import { count } from '#lib/format.ts';

	interface Props {
		report: ImportReport;
		users: User[];
		choices: Record<string, string>;
		choose: (source: string, choice: string) => void;
		busy: boolean;
	}
	let { report, users, choices, choose, busy }: Props = $props();
	type Person = ImportReport['people'][number];

	const notes: Record<Person['notes'][number], string> = {
		username_taken:
			'Another account already has this username. Add their things to an account, or rename that one.',
		invalid_username:
			"This username can't be used here. Add their things to an account you make for them.",
		needs_password: 'The backup has no password for them. Set one under People.',
		limited_content:
			"They weren't allowed to see some books. Shelfphonic can't limit that yet, so their account starts turned off.",
		turned_off: 'Their account was turned off and stays off.'
	};
	const reasons: Record<ImportReport['problems'][number]['reason'], string> = {
		not_found: 'Not in your libraries here',
		several: 'Several books here fit',
		different_length: 'A recording of another length'
	};

	const sum = (parts: (string | false)[]) => parts.filter(Boolean).join(', ');
	const brings = (p: Person) =>
		sum([
			p.positions_saved > 0 && `${count(p.positions_saved, 'book')} in progress or finished`,
			p.bookmarks > 0 && count(p.bookmarks, 'bookmark'),
			p.listening_sessions > 0 && count(p.listening_sessions, 'listening session'),
			p.playlists > 0 && count(p.playlists, 'playlist')
		]);
	const choice = (p: Person) => choices[p.source_id] ?? p.user_id ?? p.action;

	const skipped = $derived(
		sum([
			report.left_out.ebook_positions > 0 &&
				count(report.left_out.ebook_positions, 'place in an ebook', 'places in ebooks'),
			report.left_out.podcast_positions > 0 &&
				count(report.left_out.podcast_positions, 'podcast episode'),
			report.left_out.deleted_books > 0 &&
				count(
					report.left_out.deleted_books,
					'place in a book Audiobookshelf no longer had',
					'places in books Audiobookshelf no longer had'
				)
		])
	);
	const emptyLists = $derived(
		sum([
			report.left_out.collections > 0 && count(report.left_out.collections, 'collection'),
			report.left_out.playlists > 0 && count(report.left_out.playlists, 'playlist')
		])
	);
</script>

<section class="mt-8">
	<h2 class="title-section">People</h2>
	<ul class="mt-2">
		{#each report.people as person (person.source_id)}
			<li class="border-b border-line py-4">
				<div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
					<h3 class="min-w-0 font-medium break-words">{person.username}</h3>
					{#if report.applied}
						<span class="text-soft">
							{person.action === 'skip'
								? 'Skipped'
								: person.action === 'create'
									? 'New account'
									: `Added to ${users.find((u) => u.id === person.user_id)?.username ?? 'an account'}`}
						</span>
					{:else}
						<select
							class="field w-56"
							aria-label="What to do with {person.username}"
							value={choice(person)}
							onchange={(e) => choose(person.source_id, e.currentTarget.value)}
							disabled={busy}
						>
							<option value="create">Make a new account</option>
							{#each users as user (user.id)}
								<option value={user.id}>Add to {user.username}</option>
							{/each}
							<option value="skip">Skip</option>
						</select>
					{/if}
				</div>
				{#if person.action !== 'skip'}
					<p class="mt-1 text-sm text-soft">
						{brings(person) || 'Nothing new to bring over'}{#if person.action === 'create'}.
							{person.role === 'admin' ? 'Administrator' : 'Member'}{#if person.libraries}, sees {person
									.libraries.length > 0
									? person.libraries.join(', ')
									: 'no libraries yet'}{/if}{/if}.
					</p>
				{/if}
				{#if person.positions_newer_here > 0}
					<p class="mt-1 text-sm text-soft">
						{count(person.positions_newer_here, 'book keeps its', 'books keep their')} place from here,
						which is more recent.
					</p>
				{/if}
				{#each person.notes as note (note)}
					<p class="mt-1 text-sm text-warn">{notes[note]}</p>
				{/each}
			</li>
		{/each}
	</ul>
	{#if report.people.some((p) => p.action === 'create' && !p.notes.includes('needs_password'))}
		<p class="mt-3 text-sm text-soft">New accounts keep their Audiobookshelf password.</p>
	{/if}
</section>

<section class="mt-8">
	<h2 class="title-section">Folders</h2>
	<ul class="mt-2">
		{#each report.folders as folder, i (i)}
			<li class="border-b border-line py-3">
				<span class="break-all">{folder.path}</span>
				<span class="block text-sm text-soft">
					{#each folder.found_in as place, i (i)}
						<span class="block break-words">
							{place.books.toLocaleString()} of {count(folder.books, 'audiobook')} found in {place.library},
							{place.path}
						</span>
					{:else}
						{folder.books === 0
							? 'No audiobooks'
							: `None of ${count(folder.books, 'audiobook')} found by folder`}
					{/each}
				</span>
			</li>
		{/each}
	</ul>
</section>

<section class="mt-8">
	<h2 class="title-section">Books</h2>
	<p class="mt-2 text-soft">
		{count(report.books_found, 'book')} that people listened to {report.books_found === 1
			? 'is'
			: 'are'} here.
	</p>
	{#if report.collections > 0}
		<p class="mt-2 text-soft">
			{count(report.collections, 'collection comes', 'collections come')} over.
		</p>
	{/if}
	{#if report.books_with_problems > 0}
		<details class="mt-3">
			<summary class="cursor-pointer py-2 font-medium text-warn">
				{count(report.books_with_problems, 'book needs', 'books need')} a look
			</summary>
			<p class="mt-1 text-sm text-soft">
				If a book is missing, add its folder to a library, scan, and import again. Importing twice
				doesn't add anything twice. If a recording has another length, finished books and history
				come over, but not the place in it or its bookmarks.
			</p>
			<ul class="mt-2">
				{#each report.problems as book, i (i)}
					<li class="border-b border-line py-2.5">
						<span class="break-words">{book.title || book.path}</span>
						<span class="block text-sm break-words text-soft">
							{reasons[book.reason]}: {book.path}
						</span>
					</li>
				{/each}
			</ul>
			{#if report.problems.length < report.books_with_problems}
				<p class="mt-2 text-sm text-soft">
					Only the first {report.problems.length} are listed.
				</p>
			{/if}
		</details>
	{/if}
	{#if skipped}
		<p class="mt-3 text-soft">Shelfphonic can't hold these yet, so they stay behind: {skipped}.</p>
	{/if}
	{#if emptyLists}
		<p class="mt-3 text-soft">
			Also staying behind, because none of their books are here or their owner is skipped:
			{emptyLists}.
		</p>
	{/if}
</section>
