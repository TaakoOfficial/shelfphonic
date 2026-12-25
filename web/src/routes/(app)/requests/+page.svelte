<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { tick, untrack } from 'svelte';
	import { invalidateAll } from '$app/navigation';
	import { page } from '$app/state';
	import { api, ok, type BookRequest } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { when } from '#lib/format.ts';
	import { requests } from '#lib/requests.svelte.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';
	import Answer from './Answer.svelte';
	import AskForm from './AskForm.svelte';

	let { data } = $props();
	const admin = $derived(session.user?.role === 'admin');
	const searchable = (kind: BookRequest['kind']) =>
		data.providers.some((p) => p.enabled && p.kind === `${kind}s`);

	let waitingHeading = $state<HTMLHeadingElement>();

	async function reload() {
		await invalidateAll();
		await requests.refresh(admin);
	}

	// Answers on screen are no longer news. The mark beside them stays until the next load.
	$effect(() => {
		const ids = data.answered.items.filter((r) => r.unread).map((r) => r.id);
		if (ids.length) untrack(() => void requests.seen(ids, admin));
	});

	/** The row that was acted on has moved or gone, so the focus needs somewhere to be. */
	async function moved() {
		await reload();
		await tick();
		waitingHeading?.focus();
	}

	const removing = new Task();
	async function remove(id: string) {
		if (
			await removing.run(() =>
				ok(api.DELETE('/api/v1/requests/{id}', { params: { path: { id } } }))
			)
		) {
			await moved();
		} else {
			await reload();
		}
	}

	let confirm = $state<ReturnType<typeof Confirm>>();
	let withdrawing = $state<BookRequest>();
	async function withdraw(request: BookRequest) {
		withdrawing = request;
		await tick();
		confirm?.open();
	}

	function address(key: 'waiting' | 'answered', value: number) {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- built, read once and dropped
		const params = new URLSearchParams(page.url.search);
		params.set(key, String(value));
		return `/requests?${params}`;
	}

	const detail = (r: BookRequest) =>
		[
			r.author,
			r.kind === 'ebook' ? 'Ebook' : 'Audiobook',
			admin ? (r.mine ? 'asked by you' : `asked by ${r.requested_by}`) : '',
			when(r.created_at)
		]
			.filter(Boolean)
			.join(' · ');
</script>

<svelte:head><title>Requests – {instance.name}</title></svelte:head>
<h1 class="title-page">Requests</h1>
<p class="mt-2 max-w-2xl text-soft">
	Ask for a book that isn't here. An administrator of this server answers.
</p>

<AskForm start={page.url.searchParams.get('title') ?? ''} onasked={reload} />

{#snippet pages(key: 'waiting' | 'answered', at: number, more: boolean)}
	{#if at > 0 || more}
		<nav aria-label="Pages of {key} requests" class="mt-4 flex items-center gap-3">
			{#if at > 0}<a class="button" href={address(key, at - 1)}>Previous</a>{/if}
			<span class="text-sm text-soft">Page {at + 1}</span>
			{#if more}<a class="button" href={address(key, at + 1)}>Next</a>{/if}
		</nav>
	{/if}
{/snippet}

{#snippet about(r: BookRequest)}
	<p class="font-medium break-words">{r.title}</p>
	<p class="text-sm break-words text-soft">{detail(r)}</p>
	{#if r.note}<p class="mt-1 text-sm break-words whitespace-pre-line">{r.note}</p>{/if}
{/snippet}

<section class="mt-10 max-w-3xl border-t border-line pt-6">
	<h2 class="title-section outline-none" tabindex="-1" bind:this={waitingHeading}>
		{admin ? 'Waiting for an answer' : 'Waiting'}
	</h2>
	{#if removing.error}<div class="mt-3"><Notice>{removing.error}</Notice></div>{/if}
	{#if data.open.items.length === 0}
		<p class="mt-2 text-soft">
			{admin ? 'Nobody is waiting for a book.' : 'You have nothing waiting.'}
		</p>
	{:else}
		<ul class="mt-2" aria-label="Waiting requests">
			{#each data.open.items as r (r.id)}
				<li class="border-b border-line py-3">
					<div class="flex flex-wrap items-start gap-3">
						<div class="min-w-48 flex-1">{@render about(r)}</div>
						{#if r.mine}
							<button
								class="button"
								disabled={removing.busy}
								aria-label="Withdraw {r.title}"
								onclick={() => withdraw(r)}
							>
								Withdraw
							</button>
						{/if}
					</div>
					{#if admin}
						<Answer request={r} searchable={searchable(r.kind)} onanswered={moved} />
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
	{@render pages('waiting', data.openPage, data.open.has_more)}
</section>

{#if data.answered.items.length > 0 || data.answeredPage > 0}
	<section class="mt-10 max-w-3xl">
		<h2 class="title-section">Answered</h2>
		<ul class="mt-2" aria-label="Answered requests">
			{#each data.answered.items as r (r.id)}
				<li class="flex flex-wrap items-start gap-3 border-b border-line py-3">
					<div class="min-w-48 flex-1">
						{@render about(r)}
						<p class="mt-1 text-sm break-words">
							{#if r.unread}<span class="new">New</span>{/if}
							{#if r.state === 'declined'}
								<span class="font-medium">Declined:</span> {r.reason}
							{:else}
								<span class="font-medium">Fulfilled</span>{#if r.book}:
									<a class="link underline" href="/book/{r.book.id}">{r.book.title}</a>
								{/if}
							{/if}
						</p>
					</div>
					{#if r.mine}
						<button
							class="button"
							disabled={removing.busy}
							aria-label="Clear {r.title}"
							onclick={() => remove(r.id)}
						>
							Clear
						</button>
					{/if}
				</li>
			{/each}
		</ul>
		{@render pages('answered', data.answeredPage, data.answered.has_more)}
	</section>
{/if}

<Confirm
	bind:this={confirm}
	title="Withdraw this request?"
	body="“{withdrawing?.title}” will be taken off the list."
	action="Withdraw"
	onconfirm={() => withdrawing && remove(withdrawing.id)}
/>

<style>
	.new {
		margin-right: 0.375rem;
		border-radius: 999px;
		background: var(--accent);
		padding: 0 0.5rem;
		color: var(--on-accent);
		font-size: 0.6875rem;
		font-weight: 600;
	}
</style>
