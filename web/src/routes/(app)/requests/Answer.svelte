<script lang="ts">
	/** What an administrator can do with a request that is waiting. */
	import { tick } from 'svelte';
	import { Search } from '@lucide/svelte';
	import { api, ok, type BookRequest, type RequestCandidate } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		request: BookRequest;
		/** Whether a source of free books that has this format is on. */
		searchable: boolean;
		onanswered: () => Promise<unknown>;
	}
	let { request, searchable, onanswered }: Props = $props();

	const uid = $props.id();
	const path = $derived({ id: request.id });
	const task = new Task();
	let panel = $state<'decline' | 'fulfil'>();
	let reason = $state('');
	let words = $state('');
	let found = $state<RequestCandidate[]>();
	let first = $state<HTMLElement>();
	let opener: HTMLElement | undefined;

	async function show(which: 'decline' | 'fulfil', event: MouseEvent) {
		opener = event.currentTarget as HTMLElement;
		task.error = '';
		panel = which;
		if (which === 'fulfil') {
			words = request.title;
			found = undefined;
		}
		await tick();
		first?.focus();
		if (which === 'fulfil') await search();
	}

	function close() {
		panel = undefined;
		opener?.focus();
	}

	async function search() {
		const q = words.trim();
		found = undefined;
		if (!q) return;
		await task.run(async () => {
			found = await ok(api.GET('/api/v1/requests/{id}/books', { params: { path, query: { q } } }));
		});
	}

	async function fulfil(work_id: string | null) {
		const done = await task.run(() =>
			ok(api.POST('/api/v1/requests/{id}/fulfil', { params: { path }, body: { work_id } }))
		);
		if (done) await onanswered();
	}

	async function decline(event: SubmitEvent) {
		event.preventDefault();
		const done = await task.run(() =>
			ok(api.POST('/api/v1/requests/{id}/decline', { params: { path }, body: { reason } }))
		);
		if (done) await onanswered();
	}
</script>

<div class="mt-2 flex flex-wrap gap-2">
	<button
		class="button"
		aria-expanded={panel === 'fulfil'}
		aria-label="Mark fulfilled: {request.title}"
		onclick={(e) => show('fulfil', e)}
	>
		Mark fulfilled
	</button>
	<button
		class="button"
		aria-expanded={panel === 'decline'}
		aria-label="Decline {request.title}"
		onclick={(e) => show('decline', e)}
	>
		Decline
	</button>
	{#if searchable}
		<a
			class="button"
			href="/add?find={encodeURIComponent(request.title)}&kind={request.kind}"
			aria-label="Search free sources for {request.title}"
		>
			<Search size={16} aria-hidden="true" />Search free sources
		</a>
	{/if}
</div>

{#if panel === 'decline'}
	<form class="mt-3 flex max-w-lg flex-col gap-2" onsubmit={decline}>
		<label for="{uid}-reason" class="font-medium">Why not?</label>
		<textarea
			id="{uid}-reason"
			class="field"
			rows="2"
			maxlength="500"
			required
			bind:value={reason}
			bind:this={first}></textarea>
		<p class="text-sm text-soft">The person who asked sees this.</p>
		<div class="flex gap-3">
			<button class="button button-danger" disabled={task.busy}>Decline request</button>
			<button type="button" class="button" onclick={close}>Cancel</button>
		</div>
	</form>
{:else if panel === 'fulfil'}
	<div class="mt-3 max-w-lg">
		<form
			class="flex flex-wrap items-end gap-3"
			role="search"
			aria-label="Find the book for {request.title}"
			onsubmit={(e) => {
				e.preventDefault();
				void search();
			}}
		>
			<label class="flex min-w-40 flex-1 flex-col gap-1.5 font-medium">
				Which book in the library is it?
				<input
					type="search"
					class="field font-normal"
					maxlength="200"
					autocomplete="off"
					bind:value={words}
					bind:this={first}
				/>
			</label>
			<button class="button" disabled={task.busy}>
				<Search size={16} aria-hidden="true" />Find
			</button>
		</form>
		<div aria-live="polite">
			{#if found && found.length === 0}
				<p class="mt-2 text-soft">
					No matching {request.kind} in the libraries this person can see.
				</p>
			{/if}
		</div>
		{#if found && found.length > 0}
			<ul class="mt-2" aria-label="Books for {request.title}">
				{#each found as book (book.id)}
					<li class="flex flex-wrap items-center gap-3 border-b border-line py-2">
						<div class="min-w-40 flex-1">
							<p class="font-medium">{book.title}</p>
							<p class="text-sm text-soft">{book.authors.join(', ')}</p>
						</div>
						<button
							class="button"
							disabled={task.busy}
							aria-label="Link this book: {book.title}"
							onclick={() => fulfil(book.id)}
						>
							Link this book
						</button>
					</li>
				{/each}
			</ul>
		{/if}
		<div class="mt-3 flex flex-wrap gap-3">
			<button class="button" disabled={task.busy} onclick={() => fulfil(null)}>
				Fulfilled, without a link
			</button>
			<button class="button" onclick={close}>Cancel</button>
		</div>
	</div>
{/if}
{#if task.error}<div class="mt-2"><Notice>{task.error}</Notice></div>{/if}
