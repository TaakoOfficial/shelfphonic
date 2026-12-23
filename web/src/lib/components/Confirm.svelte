<script lang="ts">
	/** Asks before something that can't be undone. */
	interface Props {
		title: string;
		body: string;
		action: string;
		onconfirm: () => void;
	}
	let { title, body, action, onconfirm }: Props = $props();
	let dialog: HTMLDialogElement;
	const id = $props.id();

	export function open() {
		dialog.showModal();
	}
</script>

<dialog
	bind:this={dialog}
	aria-labelledby={id}
	class="m-auto w-full max-w-md rounded-md border border-line bg-raised p-6 text-ink backdrop:bg-black/60"
>
	<h2 {id} class="title-section">{title}</h2>
	<p class="mt-2 text-soft">{body}</p>
	<form method="dialog" class="mt-6 flex justify-end gap-3">
		<button class="button">Keep it</button>
		<button class="button button-danger" onclick={onconfirm}>{action}</button>
	</form>
</dialog>
