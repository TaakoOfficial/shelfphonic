<script lang="ts">
	import { tick } from 'svelte';
	import { Bookmark, Pencil, X } from '@lucide/svelte';
	import { api, ok, unreachable, type Mark } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { timestamp } from '#lib/format.ts';
	import { marksWithPending, type Op } from '#lib/offline/pending.ts';
	import * as store from '#lib/offline/store.ts';
	import { sync } from '#lib/offline/sync.svelte.ts';
	import { player } from '#lib/player.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	/** The recording that is playing. */
	let { edition }: { edition: string } = $props();

	const id = $props.id();
	const task = new Task();
	let panel = $state<HTMLElement>();
	let heading = $state<HTMLElement>();
	/** What the server is known to hold. */
	let confirmed = $state.raw<Mark[] | null>(null);
	/** As it will be once what waits has been sent. Null until it is known. */
	const marks = $derived.by(() => {
		const waiting = Object.values(sync.queue).some((op) => op.edition === edition);
		if (!confirmed && !waiting) return null;
		return marksWithPending(confirmed ?? [], sync.queue, edition);
	});
	const problems = $derived(sync.problems.filter((p) => p.edition === edition));
	let offline = $state(false);
	/** The second being marked: where playback was when this was opened. */
	let second = $state(0);
	let name = $state('');
	/** The bookmark being renamed. */
	let renaming = $state<number | null>(null);
	let newName = $state('');

	const taken = $derived(marks?.find((m) => m.seconds === second));

	async function load() {
		const params = { path: { id: edition } };
		await sync.flush();
		try {
			confirmed = await ok(api.GET('/api/v1/editions/{id}/bookmarks', { params }));
			offline = false;
			const user = session.user?.id;
			if (user) void store.rememberBookmarks(user, edition, confirmed).catch(() => undefined);
		} catch (error) {
			if (!unreachable(error)) throw error;
			offline = true;
			const item = await store.item(edition).catch(() => undefined);
			confirmed = item && item.owner === session.user?.id ? (item.bookmarks ?? null) : null;
		}
	}

	$effect(() =>
		sync.listen((done) => {
			if (done.edition !== edition) return;
			const at = done.mark?.seconds ?? done.unmarked;
			if (at === undefined) void load().catch(() => undefined);
			else if (confirmed) {
				const rest = confirmed.filter((m) => m.seconds !== at);
				confirmed = (done.mark ? [...rest, done.mark] : rest).sort((a, b) => a.seconds - b.seconds);
			}
		})
	);

	async function toggled(event: ToggleEvent) {
		if (event.newState !== 'open') return;
		second = Math.floor(player.position / 1000);
		renaming = null;
		const suggested = () =>
			taken?.title ?? (player.chapters.length > 1 ? (player.chapter?.title ?? '') : '');
		const first = suggested();
		name = first;
		await task.run(load);
		// What has been typed meanwhile stays.
		if (name === first) name = suggested();
	}

	/** Queues a change, and fails if the server refused it. */
	async function send(op: Op) {
		let refused = false;
		const stop = sync.listen(({ edition: book, from, mark, unmarked }) => {
			const same = 'seconds' in from && 'seconds' in op && from.seconds === op.seconds;
			// A refusal comes with nothing confirmed.
			if (book === op.edition && same && !mark && unmarked === undefined) refused = true;
		});
		await sync.put(op);
		stop();
		if (refused) throw new Error(sync.problems.at(-1)?.message ?? 'That could not be saved.');
	}

	const put = async (seconds: number, title: string, layout?: number) => {
		const base = marks?.find((m) => m.seconds === seconds)?.title;
		const tidy = title.trim().slice(0, 500);
		await send({ do: 'mark', edition, seconds, title: tidy, base, layout, at: Date.now(), rev: 0 });
	};

	function add(event: SubmitEvent) {
		event.preventDefault();
		void task.run(
			() => put(second, name, player.edition?.layout),
			`Saved at ${timestamp(second * 1000)}.`
		);
	}

	async function rename(event: SubmitEvent, seconds: number) {
		event.preventDefault();
		if (!(await task.run(() => put(seconds, newName), 'Renamed.'))) return;
		renaming = null;
		await tick();
		document.getElementById(`${id}-rename-${seconds}`)?.focus();
	}

	async function remove(seconds: number) {
		const seen = marks?.find((m) => m.seconds === seconds)?.title;
		const done = await task.run(
			() => send({ do: 'unmark', edition, seconds, seen, at: Date.now(), rev: 0 }),
			'Bookmark removed.'
		);
		if (!done) return;
		await tick();
		heading?.focus();
	}

	const label = (mark: Mark) => mark.title || `Bookmark at ${timestamp(mark.seconds * 1000)}`;
</script>

<button class="control" popovertarget={id} aria-label="Bookmarks" title="Bookmarks">
	<Bookmark size={20} />
</button>

<div {id} popover class="panel marks" bind:this={panel} ontoggle={toggled}>
	<h2 class="px-1 pb-2 font-semibold outline-none" tabindex="-1" bind:this={heading}>Bookmarks</h2>

	<form class="flex flex-col gap-2 border-b border-line px-1 pb-3" onsubmit={add}>
		<label for="{id}-name" class="text-sm text-soft">
			Name for {timestamp(second * 1000)}
		</label>
		<div class="flex gap-2">
			<input id="{id}-name" class="field min-w-0" maxlength="500" bind:value={name} />
			<button class="button button-main shrink-0" disabled={task.busy}>
				{taken ? 'Rename' : 'Add'}
			</button>
		</div>
	</form>

	{#if offline}
		<p class="px-1 pt-3 text-sm text-soft" role="status">
			You're offline. Changes are saved on this device and sent when the connection returns.
		</p>
	{/if}
	{#if task.error}<div class="mt-2 px-1"><Notice>{task.error}</Notice></div>{/if}
	{#each problems as problem (problem.id)}
		<div class="mt-2 px-1">
			<Notice>
				{problem.message}
				{#if problem.text}<span class="block break-words">“{problem.text}”</span>{/if}
			</Notice>
			<button class="button mt-1" onclick={() => sync.dismiss(problem.id)}>Dismiss</button>
		</div>
	{/each}
	<p class="sr-only" role="status">{task.done}</p>

	{#if marks?.length === 0}
		<p class="px-1 pt-3 text-soft">No bookmarks in this recording yet.</p>
	{/if}
	<ul aria-label="Saved bookmarks">
		{#each marks ?? [] as mark (mark.seconds)}
			<li class="flex items-center gap-1">
				{#if renaming === mark.seconds}
					<form class="flex flex-1 gap-2 py-1" onsubmit={(e) => rename(e, mark.seconds)}>
						<!-- svelte-ignore a11y_autofocus (it replaces the button that was pressed) -->
						<input
							class="field min-w-0"
							maxlength="500"
							aria-label="New name"
							autofocus
							bind:value={newName}
						/>
						<button class="button shrink-0" disabled={task.busy}>Save</button>
					</form>
				{:else}
					<button
						class="place"
						onclick={() => {
							player.seek(mark.seconds * 1000);
							panel?.hidePopover();
						}}
					>
						<span class="min-w-0 break-words">{label(mark)}</span>
						<span class="text-soft tabular-nums">{timestamp(mark.seconds * 1000)}</span>
					</button>
					<button
						id="{id}-rename-{mark.seconds}"
						class="control"
						onclick={() => {
							renaming = mark.seconds;
							newName = mark.title;
						}}
						aria-label="Rename {label(mark)}"
					>
						<Pencil size={16} />
					</button>
					<button
						class="control"
						onclick={() => remove(mark.seconds)}
						disabled={task.busy}
						aria-label="Remove {label(mark)}"
					>
						<X size={18} />
					</button>
				{/if}
			</li>
		{/each}
	</ul>
</div>

<style>
	.marks {
		position: fixed;
		inset: auto 0.5rem 0.5rem auto;
		width: min(26rem, calc(100% - 1rem));
		max-height: min(32rem, 70dvh);
		margin: 0;
		overflow-y: auto;
		padding: 0.75rem 0.5rem;
		color: var(--ink);
		box-shadow: 0 8px 30px rgb(0 0 0 / 0.4);
	}
	.control {
		display: grid;
		width: 2.75rem;
		height: 2.75rem;
		flex: none;
		place-items: center;
		border-radius: 999px;
		color: var(--soft);
	}
	.control:hover {
		background: var(--raised);
		color: var(--ink);
	}
	.place {
		display: flex;
		min-height: 2.75rem;
		min-width: 0;
		flex: 1;
		align-items: center;
		justify-content: space-between;
		gap: 1rem;
		border-radius: 0.5rem;
		padding: 0.5rem 0.25rem;
		text-align: left;
	}
	.place:hover {
		background: var(--raised);
	}
</style>
