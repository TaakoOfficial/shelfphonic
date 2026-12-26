<script lang="ts">
	import { untrack } from 'svelte';
	import { api, ok, type Library, type WorkPage } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import RuleRows from '#lib/components/RuleRows.svelte';
	import Shelf from '#lib/components/Shelf.svelte';
	import { count } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { condition, type Rules, type Field as RuleField } from '#lib/smart.ts';
	import { Task } from '#lib/task.svelte.ts';

	export interface Draft {
		library_id: string;
		name: string;
		description: string;
		shared: boolean;
		rules: Rules;
	}
	interface Props {
		libraries: Library[];
		/** The saved one being changed. Its library and who sees it stay. */
		saved?: Draft;
		onsave: (draft: Draft) => Promise<void>;
		oncancel: () => void;
	}
	let { libraries, saved, onsave, oncancel }: Props = $props();

	// A copy to edit; a newly loaded page makes a new form.
	const start = untrack(() => (saved ? $state.snapshot(saved) : undefined));
	let library = $state(start?.library_id ?? untrack(() => libraries[0]?.id ?? ''));
	let name = $state(start?.name ?? '');
	let description = $state(start?.description ?? '');
	let shared = $state(start?.shared ?? false);
	let match = $state<Rules['match']>(start?.rules.match ?? 'all');
	let conditions = $state(start ? (start.rules.conditions ?? []) : [condition()]);
	let groups = $state(start?.rules.groups ?? []);

	const rules = (): Rules => ({ match, conditions, groups });
	const task = new Task();
	const trying = new Task();
	let preview = $state<WorkPage>();
	// A shown result belongs to the rules it was asked for.
	$effect(() => {
		void JSON.stringify([library, rules()]);
		preview = undefined;
	});

	const id = $props.id();
	const lists: Partial<Record<RuleField, string>> = {
		author: `${id}-author`,
		narrator: `${id}-narrator`,
		series: `${id}-series`,
		genre: `${id}-genre`,
		language: `${id}-language`
	};
	const names = Promise.all(
		(['authors', 'narrators', 'series', 'genres'] as const).map(async (what) =>
			(await ok(api.GET(`/api/v1/${what}`))).map((entry) => entry.name)
		)
	);
	const languages = $derived(ok(api.GET('/api/v1/languages', { params: { query: { library } } })));

	async function save(event: SubmitEvent) {
		event.preventDefault();
		const draft = { library_id: library, name, description, shared, rules: rules() };
		await task.run(() => onsave(draft));
	}
	const tryRules = () =>
		trying.run(async () => {
			const body = { library_id: library, rules: rules() };
			preview = await ok(api.POST('/api/v1/smart-collections/preview', { body }));
		});
</script>

<form class="flex max-w-3xl flex-col gap-5" onsubmit={save}>
	<div class="flex max-w-md flex-col gap-4">
		<Field label="Name" bind:value={name} required maxlength={200} />
		<div class="flex flex-col gap-1.5">
			<label for="{id}-description" class="font-medium">Description</label>
			<textarea
				id="{id}-description"
				class="field"
				rows="2"
				maxlength="2000"
				bind:value={description}></textarea>
		</div>
		{#if !saved}
			{#if libraries.length > 1}
				<label class="flex flex-col gap-1.5 font-medium">
					Library
					<select class="field font-normal" bind:value={library}>
						{#each libraries as entry (entry.id)}
							<option value={entry.id}>{entry.name}</option>
						{/each}
					</select>
				</label>
			{/if}
			{#if session.user?.can_edit}
				<label class="flex items-center gap-2">
					<input type="checkbox" class="size-5 accent-accent" bind:checked={shared} />
					Show to everyone with the library
				</label>
			{/if}
		{/if}
	</div>

	<fieldset class="panel p-4">
		<legend class="px-1 font-semibold">Rules</legend>
		<label class="mb-3 flex flex-wrap items-center gap-2">
			Books that match
			<select class="field w-auto" bind:value={match} aria-label="Match">
				<option value="all">all</option>
				<option value="any">any</option>
			</select>
			of these
		</label>
		<RuleRows bind:conditions {lists} group="Rules" />

		{#each groups as group, i (group)}
			<fieldset class="mt-4 border-l-2 border-line pl-4">
				<legend class="sr-only">Group {i + 1}</legend>
				<div class="mb-3 flex flex-wrap items-center justify-between gap-2">
					<label class="flex flex-wrap items-center gap-2">
						A group matching
						<select
							class="field w-auto"
							bind:value={group.match}
							aria-label="Match in group {i + 1}"
						>
							<option value="any">any</option>
							<option value="all">all</option>
						</select>
						of
					</label>
					<button type="button" class="button" onclick={() => groups.splice(i, 1)}>
						Remove group <span class="sr-only">{i + 1}</span>
					</button>
				</div>
				<RuleRows bind:conditions={group.conditions} {lists} group="group {i + 1}" />
			</fieldset>
		{/each}
		{#if groups.length < 5}
			<button
				type="button"
				class="button mt-4"
				onclick={() => groups.push({ match: 'any', conditions: [condition()] })}
			>
				Add a group
			</button>
		{/if}
	</fieldset>

	{#await names then [authors = [], narrators = [], series = [], genres = []]}
		{#each [['author', authors], ['narrator', narrators], ['series', series], ['genre', genres]] as const as [field, options] (field)}
			<datalist id="{id}-{field}">
				{#each options as option, i (i)}<option value={option}></option>{/each}
			</datalist>
		{/each}
	{/await}
	{#await languages then options}
		<datalist id="{id}-language">
			{#each options as option (option)}<option value={option}></option>{/each}
		</datalist>
	{/await}

	{#if task.error}<Notice>{task.error}</Notice>{/if}
	<div class="flex flex-wrap gap-3">
		<button class="button button-main" disabled={task.busy}>Save</button>
		<button type="button" class="button" onclick={tryRules} disabled={trying.busy}>
			Show matches
		</button>
		<button type="button" class="button" onclick={oncancel}>Cancel</button>
	</div>
</form>

{#if trying.error}<div class="mt-4"><Notice>{trying.error}</Notice></div>{/if}
<p class="mt-4 text-soft" role="status">
	{#if preview}
		{preview.total === 0 ? 'No books match.' : `${count(preview.total, 'book')} match.`}
	{/if}
</p>
{#if preview && preview.items.length > 0}
	<div class="mt-3"><Shelf works={preview.items} single label="Matching books" /></div>
{/if}
