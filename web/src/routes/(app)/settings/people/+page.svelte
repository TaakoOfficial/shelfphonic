<script lang="ts">
	import { invalidateAll } from '$app/navigation';
	import PersonForm from './PersonForm.svelte';
	import { when } from '#lib/format.ts';

	let { data } = $props();
	let open = $state<string | null>(null);

	async function finished() {
		await invalidateAll();
		open = null;
	}
</script>

<svelte:head><title>People – Shelfphonic</title></svelte:head>
<div class="flex flex-wrap items-center justify-between gap-4">
	<h1 class="title-page">People</h1>
	{#if open !== 'new'}
		<button class="button button-main" onclick={() => (open = 'new')}>Add a person</button>
	{/if}
</div>

{#if open === 'new'}
	<section class="mt-6 border-b border-line pb-8">
		<h2 class="title-section mb-4">New account</h2>
		<PersonForm libraries={data.libraries} {finished} cancel={() => (open = null)} />
	</section>
{/if}

<ul class="mt-4">
	{#each data.users as user (user.id)}
		<li class="border-b border-line py-4">
			<div class="flex items-center justify-between gap-4">
				<div>
					<h2 class="title-section">{user.username}</h2>
					<p class="text-sm text-soft">
						{user.role === 'admin' ? 'Administrator' : 'Member'}{user.is_active
							? ''
							: ', turned off'}{user.last_seen_at
							? `, last seen ${when(user.last_seen_at)}`
							: ', never signed in'}{user.two_factor ? ', two-step sign-in' : ''}{user.passkeys
							? `, ${user.passkeys === 1 ? '1 passkey' : `${user.passkeys} passkeys`}`
							: ''}{user.provider_linked ? ', linked to the provider' : ''}
					</p>
				</div>
				{#if open !== user.id}
					<button class="button" onclick={() => (open = user.id)} aria-label="Edit {user.username}">
						Edit
					</button>
				{/if}
			</div>
			{#if open === user.id}
				<div class="mt-5">
					<PersonForm {user} libraries={data.libraries} {finished} cancel={() => (open = null)} />
				</div>
			{/if}
		</li>
	{/each}
</ul>
