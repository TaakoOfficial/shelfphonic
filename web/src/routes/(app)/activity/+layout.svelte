<script lang="ts">
	import { page } from '$app/state';
	let { children } = $props();
	const links = [
		{ href: '/activity', label: 'Scans' },
		{ href: '/activity/server', label: 'Server' }
	];
</script>

<nav aria-label="Activity" class="mb-5 flex gap-1">
	{#each links as { href, label } (href)}
		<a
			{href}
			aria-current={page.url.pathname === href ? 'page' : undefined}
			class="rounded-md px-3 py-2.5 text-soft hover:text-ink aria-[current]:bg-raised aria-[current]:font-medium aria-[current]:text-ink"
		>
			{label}
		</a>
	{/each}
</nav>
{@render children()}
