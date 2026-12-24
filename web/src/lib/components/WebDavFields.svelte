<script lang="ts">
	import type { NewWebDav } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';

	// A server that asks for no sign-in gets an empty user name and password.
	let { folder = $bindable() }: { folder: Required<NewWebDav> } = $props();
</script>

<Field
	label="Folder address"
	hint="The WebDAV address of the folder with your books, such as https://cloud.example.com/dav/books. A server on your own network also has to be allowed with SHELFPHONIC_OUTBOUND_ALLOW."
	type="url"
	bind:value={folder.address}
	spellcheck={false}
	required
/>
<Field
	label="User name"
	hint="Leave this and the password empty if the server asks for neither."
	bind:value={folder.username}
	autocomplete="off"
	autocapitalize="none"
	spellcheck={false}
/>
<Field
	label="Password"
	hint="Stored encrypted on the server and not shown again. An account or app password that can only read is enough."
	type="password"
	bind:value={folder.password}
	autocomplete="off"
/>
