<script lang="ts">
	/** What a change to how an account is signed in to asks for. */
	import Field from '#lib/components/Field.svelte';

	interface Props {
		hasPassword: boolean;
		twoFactor: boolean;
		password: string;
		code: string;
	}
	let { hasPassword, twoFactor, password = $bindable(), code = $bindable() }: Props = $props();
</script>

{#if hasPassword}
	<Field
		label="Current password"
		type="password"
		bind:value={password}
		autocomplete="current-password"
		required
	/>
{:else}
	<p class="text-sm text-soft">
		Your account has no password, so this works only within ten minutes of signing in.
	</p>
{/if}
{#if twoFactor}
	<Field
		label="Code"
		hint="From your authenticator app, or a recovery code."
		bind:value={code}
		autocomplete="one-time-code"
		autocapitalize="none"
		spellcheck="false"
		required
	/>
{/if}
