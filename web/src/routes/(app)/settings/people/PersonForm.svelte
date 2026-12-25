<script lang="ts">
	import { untrack } from 'svelte';
	import { api, ok, type Library, type User } from '#lib/api/client.ts';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import { AGES, localDay } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		user?: User;
		libraries: Library[];
		finished: () => Promise<void>;
		cancel: () => void;
	}
	let { user, libraries, finished, cancel }: Props = $props();

	let form = $state(
		untrack(() => ({
			username: user?.username ?? '',
			password: '',
			admin: user?.role === 'admin',
			is_active: user?.is_active ?? true,
			can_download: user?.can_download ?? true,
			can_edit: user?.can_edit ?? false,
			can_manage_podcasts: user?.can_manage_podcasts ?? false,
			can_add_books: user?.can_add_books ?? false,
			all_libraries: user?.all_libraries ?? true,
			library_ids: user?.library_ids ?? [],
			allow_unrated: user?.allow_unrated ?? false
		}))
	);
	/** The limits as typed or chosen. Empty means there is none. */
	const dayOf = (at?: number | null) => (at ? localDay(new Date(at)) : '');
	let limits = $state(
		untrack(() => ({
			lastDay: dayOf(user?.expires_at),
			streams: user?.max_streams?.toString() ?? '',
			age: user?.max_age_rating?.toString() ?? ''
		}))
	);
	/** The end of that day here. A day left as it was keeps its exact time. */
	function expiry(): number | null {
		if (!limits.lastDay) return null;
		if (user?.expires_at && limits.lastDay === dayOf(user.expires_at)) return user.expires_at;
		return new Date(`${limits.lastDay}T23:59:59.999`).getTime();
	}
	const ageId = $props.id();
	const task = new Task();
	let confirm = $state<Confirm>();
	let confirmReset = $state<Confirm>();
	let confirmPasskeys = $state<Confirm>();
	let confirmUnlink = $state<Confirm>();

	async function save(event: SubmitEvent) {
		event.preventDefault();
		const { admin, is_active, password, ...rest } = form;
		const body = {
			...rest,
			role: admin ? ('admin' as const) : ('user' as const),
			expires_at: expiry(),
			max_streams: limits.streams ? Number(limits.streams) : null,
			max_age_rating: limits.age ? Number(limits.age) : null
		};
		const saved = await task.run(() =>
			user
				? ok(
						api.PATCH('/api/v1/users/{id}', {
							params: { path: { id: user.id } },
							body: { ...body, is_active, password: password || null }
						})
					)
				: ok(api.POST('/api/v1/users', { body: { ...body, password } }))
		);
		if (saved) await finished();
	}

	async function resetTwoFactor() {
		if (!user) return;
		const path = { id: user.id };
		const reset = () => ok(api.DELETE('/api/v1/users/{id}/two-factor', { params: { path } }));
		if (await task.run(reset)) await finished();
	}

	async function resetPasskeys() {
		if (!user) return;
		const path = { id: user.id };
		const reset = () => ok(api.DELETE('/api/v1/users/{id}/passkeys', { params: { path } }));
		if (await task.run(reset)) await finished();
	}

	async function unlink() {
		if (!user) return;
		const path = { id: user.id };
		const reset = () => ok(api.DELETE('/api/v1/users/{id}/oidc', { params: { path } }));
		if (await task.run(reset)) await finished();
	}

	async function remove() {
		if (!user) return;
		const path = { id: user.id };
		if (await task.run(() => ok(api.DELETE('/api/v1/users/{id}', { params: { path } }))))
			await finished();
	}
</script>

{#snippet option(
	label: string,
	key:
		| 'admin'
		| 'is_active'
		| 'can_download'
		| 'can_edit'
		| 'can_manage_podcasts'
		| 'can_add_books'
		| 'all_libraries'
)}
	<label class="flex min-h-9 items-center gap-3">
		<input type="checkbox" class="size-5 accent-accent" bind:checked={form[key]} />
		{label}
	</label>
{/snippet}

<form class="flex max-w-md flex-col gap-4" onsubmit={save}>
	<Field
		label="Username"
		bind:value={form.username}
		autocomplete="off"
		autocapitalize="none"
		required
	/>
	<Field
		label={user ? 'New password' : 'Password'}
		type="password"
		hint={user
			? 'Leave empty to keep the current one. Changing it signs them out.'
			: 'At least 10 characters.'}
		bind:value={form.password}
		minlength={10}
		autocomplete="new-password"
		required={!user}
	/>
	<fieldset>
		<legend class="mb-1 font-medium">Permissions</legend>
		{#if user}{@render option('Can sign in', 'is_active')}{/if}
		{@render option('Administrator: manages the server and sees everything', 'admin')}
		{#if !form.admin}
			{@render option('Download files', 'can_download')}
			{@render option('Edit book details', 'can_edit')}
			{@render option('Add podcasts and download episodes', 'can_manage_podcasts')}
			{@render option('Add free books from the sources that are on', 'can_add_books')}
			{@render option('See every library, including new ones', 'all_libraries')}
		{/if}
	</fieldset>
	{#if !form.admin && !form.all_libraries}
		<fieldset>
			<legend class="mb-1 font-medium">Libraries they can see</legend>
			{#each libraries as library (library.id)}
				<label class="flex min-h-9 items-center gap-3">
					<input
						type="checkbox"
						class="size-5 accent-accent"
						value={library.id}
						bind:group={form.library_ids}
					/>
					{library.name}
				</label>
			{:else}
				<p class="text-soft">There are no libraries yet.</p>
			{/each}
		</fieldset>
	{/if}
	<fieldset class="flex flex-col gap-4">
		<legend class="mb-2 font-medium">Limits</legend>
		<Field
			label="Last day they can sign in"
			type="date"
			hint="After this day the account can't be used in any way. Leave empty for no end."
			bind:value={limits.lastDay}
		/>
		<Field
			label="Things played at once"
			inputmode="numeric"
			pattern="[1-9][0-9]?|100"
			hint="From 1 to 100. Leave empty for no limit. Downloads are not counted: that is the download permission."
			bind:value={limits.streams}
		/>
		{#if !form.admin}
			<div class="flex flex-col gap-1.5">
				<label for={ageId} class="font-medium">Highest age rating they can see</label>
				<select id={ageId} class="field" bind:value={limits.age}>
					<option value="">No limit</option>
					{#each AGES as age (age)}
						<option value={String(age)}>{age === 0 ? 'All ages only' : `Up to ${age}`}</option>
					{/each}
				</select>
			</div>
			{#if limits.age}
				<label class="flex min-h-9 items-center gap-3">
					<input type="checkbox" class="size-5 accent-accent" bind:checked={form.allow_unrated} />
					Also show books that have no age rating
				</label>
			{/if}
		{/if}
	</fieldset>
	{#if user?.two_factor && user.id !== session.user?.id}
		<div>
			<p class="mb-2 text-soft">
				Lost their authenticator and recovery codes? Resetting lets them sign in with their password
				alone, and signs them out.
			</p>
			<button type="button" class="button" onclick={() => confirmReset?.open()}>
				Reset two-step sign-in
			</button>
		</div>
	{/if}
	{#if user && user.id !== session.user?.id && (user.passkeys > 0 || user.provider_linked)}
		<div>
			<p class="mb-2 text-soft">
				Lost a device, or a provider account in the wrong hands? Removing these signs them out. Set
				a new password too if they have no other way in.
			</p>
			<div class="flex flex-wrap gap-3">
				{#if user.passkeys > 0}
					<button type="button" class="button" onclick={() => confirmPasskeys?.open()}>
						Remove passkeys
					</button>
				{/if}
				{#if user.provider_linked}
					<button type="button" class="button" onclick={() => confirmUnlink?.open()}>
						Unlink provider account
					</button>
				{/if}
			</div>
		</div>
	{/if}
	{#if task.error}<Notice>{task.error}</Notice>{/if}
	<div class="flex flex-wrap gap-3">
		<button class="button button-main" disabled={task.busy}>
			{user ? 'Save changes' : 'Create account'}
		</button>
		<button type="button" class="button" onclick={cancel}>Cancel</button>
		{#if user}
			<button type="button" class="button button-danger" onclick={() => confirm?.open()}>
				Delete account
			</button>
		{/if}
	</div>
</form>

{#if user}
	<Confirm
		bind:this={confirm}
		title="Delete {user.username}?"
		body="The account and its settings are removed for good. To block sign-in for now, turn off “Can sign in” instead."
		action="Delete account"
		onconfirm={remove}
	/>
	<Confirm
		bind:this={confirmReset}
		title="Reset two-step sign-in for {user.username}?"
		body="Their password alone will sign them in until they set it up again. They are signed out everywhere."
		action="Reset"
		onconfirm={resetTwoFactor}
	/>
	<Confirm
		bind:this={confirmPasskeys}
		title="Remove all passkeys of {user.username}?"
		body="None of them will sign in any more. They are signed out everywhere."
		action="Remove"
		onconfirm={resetPasskeys}
	/>
	<Confirm
		bind:this={confirmUnlink}
		title="Unlink {user.username} from the provider?"
		body="Signing in at the provider will no longer open this account. They are signed out everywhere."
		action="Unlink"
		onconfirm={unlink}
	/>
{/if}
