<script lang="ts">
	import { onMount } from 'svelte';
	import { api, messageOf, ok, type RatingSuggestion } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		/** Only those of this book, which is then not named. */
		workId?: string;
		/** Called after a suggestion was accepted. */
		onaccepted?: () => Promise<void>;
		/** Changing it reads the list again. */
		seen?: unknown;
	}
	let { workId, onaccepted, seen }: Props = $props();

	let items = $state<RatingSuggestion[]>([]);
	let total = $state(0);
	let failed = $state('');
	let mounted = $state(false);
	const deciding = new Task();
	let lowering = $state<RatingSuggestion>();
	let confirm = $state<Confirm>();

	async function load() {
		try {
			const query = workId ? { work_id: workId } : {};
			const page = await ok(api.GET('/api/v1/rating-suggestions', { params: { query } }));
			items = page.items;
			total = page.total;
			failed = '';
		} catch (error) {
			failed = messageOf(error);
		}
	}
	onMount(() => (mounted = true));
	$effect(() => {
		void seen;
		if (mounted) void load();
	});

	function accept(item: RatingSuggestion, allowLower: boolean) {
		const params = { path: { work_id: item.work_id, source: item.source } };
		const body = { age: item.age, allow_lower: allowLower };
		void deciding.run(async () => {
			await ok(api.POST('/api/v1/rating-suggestions/{work_id}/{source}/accept', { params, body }));
			await load();
			await onaccepted?.();
		}, `Age rating of ${item.title} set to ${item.age}.`);
	}
	function choose(item: RatingSuggestion) {
		if (item.current != null && item.age < item.current) {
			lowering = item;
			confirm?.open();
		} else {
			accept(item, false);
		}
	}
	function dismiss(item: RatingSuggestion) {
		const params = { path: { work_id: item.work_id, source: item.source } };
		void deciding.run(async () => {
			await ok(api.DELETE('/api/v1/rating-suggestions/{work_id}/{source}', { params }));
			await load();
		});
	}
</script>

{#if items.length > 0 || failed || deciding.done || deciding.error}
	<section class="mt-10 border-t border-line pt-6" aria-labelledby="ages-heading">
		<h2 id="ages-heading" class="title-section">Suggested age ratings</h2>
		<p class="mt-2 text-soft">
			Ages that online sources give. Nothing changes until you accept one. A rated book is shown to
			accounts whose limit is that age or higher, including accounts that don't see unrated books.
		</p>
		{#if failed}<div class="mt-3"><Notice>{failed}</Notice></div>{/if}
		{#if deciding.error}<div class="mt-3"><Notice>{deciding.error}</Notice></div>{/if}
		{#if deciding.done}<div class="mt-3"><Notice tone="done">{deciding.done}</Notice></div>{/if}
		<ul class="mt-3">
			{#each items as item (`${item.work_id} ${item.source}`)}
				<li class="flex flex-wrap items-center justify-between gap-3 border-b border-line py-3">
					<span class="min-w-0 flex-1 break-words">
						{#if !workId}
							<a class="block font-serif font-semibold hover:underline" href="/book/{item.work_id}">
								{item.title}
							</a>
						{/if}
						<span class="block">
							Age {item.age} from {item.source_name}; now {item.current ?? 'unrated'}.
							{#if item.current != null && item.age < item.current}
								<span class="text-warn">Lower than now.</span>
							{/if}
						</span>
						<span class="block text-sm text-soft">It says: “{item.statement}”</span>
					</span>
					<span class="flex gap-3">
						<button class="button" onclick={() => choose(item)} disabled={deciding.busy}>
							Accept <span class="sr-only">age {item.age} for {item.title}</span>
						</button>
						<button class="button" onclick={() => dismiss(item)} disabled={deciding.busy}>
							Dismiss <span class="sr-only">age {item.age} for {item.title}</span>
						</button>
					</span>
				</li>
			{/each}
		</ul>
		{#if total > items.length}
			<p class="mt-2 text-sm text-soft">
				Showing {items.length} of {total}. More appear as you decide.
			</p>
		{/if}
	</section>
{/if}

<Confirm
	bind:this={confirm}
	title="Lower the age rating?"
	body={lowering
		? `${lowering.title} goes from ${lowering.current} to ${lowering.age}. Accounts with a limit of ${lowering.age} or more would then see it.`
		: ''}
	action="Lower it"
	onconfirm={() => lowering && accept(lowering, true)}
/>
