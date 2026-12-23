<script lang="ts">
	import type { NewS3 } from '#lib/api/client.ts';
	import Field from '#lib/components/Field.svelte';

	// The server fills in a region and the whole bucket when those are left empty.
	let { bucket = $bindable() }: { bucket: Required<NewS3> } = $props();
</script>

<Field
	label="Server address"
	hint="Such as https://s3.eu-central-1.amazonaws.com. A server on your own network also has to be allowed with SHELFPHONIC_OUTBOUND_ALLOW."
	type="url"
	bind:value={bucket.endpoint}
	spellcheck={false}
	required
/>
<Field
	label="Bucket"
	bind:value={bucket.bucket}
	autocapitalize="none"
	spellcheck={false}
	required
/>
<Field
	label="Folder in the bucket"
	hint="Leave empty to use the whole bucket."
	bind:value={bucket.prefix}
	autocapitalize="none"
	spellcheck={false}
/>
<Field
	label="Region"
	hint="Leave empty unless your provider names one."
	bind:value={bucket.region}
	autocapitalize="none"
	spellcheck={false}
/>
<Field
	label="Access key"
	bind:value={bucket.access_key}
	autocomplete="off"
	autocapitalize="none"
	spellcheck={false}
	required
/>
<Field
	label="Secret key"
	hint="Stored encrypted on the server and not shown again. Keys that can only read are enough."
	type="password"
	bind:value={bucket.secret_key}
	autocomplete="off"
	required
/>
