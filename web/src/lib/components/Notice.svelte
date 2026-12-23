<script lang="ts">
	import type { Snippet } from 'svelte';
	interface Props {
		tone?: 'problem' | 'done';
		children: Snippet;
	}
	let { tone = 'problem', children }: Props = $props();
</script>

<p
	role={tone === 'problem' ? 'alert' : 'status'}
	class="border-l-2 py-1 pl-3 whitespace-pre-line {tone === 'problem'
		? 'border-danger text-danger'
		: 'border-accent'}"
>
	{@render children()}
</p>
