<script lang="ts">
	import { page } from '$app/state';
	import { session } from '#lib/session.svelte.ts';
	let { children } = $props();
	const links = $derived([
		{ href: '/settings', label: 'Your account' },
		{ href: '/settings/listening', label: 'Listening history' },
		{ href: '/settings/email', label: 'Email and e-readers' },
		{ href: '/settings/apps', label: 'Reading apps' },
		{ href: '/settings/api-keys', label: 'API keys' },
		...(session.user?.role === 'admin'
			? [
					{ href: '/settings/libraries', label: 'Libraries' },
					{ href: '/settings/sources', label: 'Content sources' },
					{ href: '/settings/people', label: 'People' },
					{ href: '/settings/sign-in', label: 'Sign-in provider' },
					{ href: '/settings/import', label: 'Import' },
					{ href: '/settings/made-files', label: 'Made files' },
					{ href: '/settings/mail', label: 'Mail server' },
					{ href: '/settings/backups', label: 'Backups' },
					{ href: '/settings/webhooks', label: 'Webhooks' },
					{ href: '/settings/plugins', label: 'Plugins' }
				]
			: [])
	]);
</script>

<div class="grid gap-x-12 gap-y-6 md:grid-cols-[11rem_minmax(0,42rem)]">
	<nav aria-label="Settings" class="flex gap-1 overflow-x-auto md:flex-col">
		{#each links as { href, label } (href)}
			<a
				{href}
				aria-current={page.url.pathname === href ? 'page' : undefined}
				class="shrink-0 rounded-md px-3 py-2.5 text-soft hover:text-ink aria-[current]:bg-raised aria-[current]:font-medium aria-[current]:text-ink"
			>
				{label}
			</a>
		{/each}
	</nav>
	<div>{@render children()}</div>
</div>
