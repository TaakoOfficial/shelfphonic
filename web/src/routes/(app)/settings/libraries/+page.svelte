<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { goto, invalidateAll } from '$app/navigation';
	import { api, ok } from '#lib/api/client.ts';
	import BucketFields from '#lib/components/BucketFields.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import PluginFolderFields from '#lib/components/PluginFolderFields.svelte';
	import WebDavFields from '#lib/components/WebDavFields.svelte';
	import { count } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';
	import LibraryCard from './LibraryCard.svelte';
	import RatingSuggestions from '#lib/components/RatingSuggestions.svelte';
	import LookupSetting from './LookupSetting.svelte';

	let { data } = $props();
	let name = $state('');
	let path = $state('');
	let place = $state<'folder' | 'bucket' | 'webdav' | 'plugin'>('folder');
	let plugin = $state({ plugin: '', folder: '' });
	let webdav = $state({ address: '', username: '', password: '' });
	let bucket = $state({
		endpoint: '',
		region: '',
		bucket: '',
		prefix: '',
		access_key: '',
		secret_key: ''
	});
	const adding = new Task();

	async function add(event: SubmitEvent) {
		event.preventDefault();
		const body =
			place === 'folder'
				? { name, paths: [path] }
				: place === 'bucket'
					? { name, s3: bucket }
					: place === 'webdav'
						? { name, webdav }
						: { name, plugin };
		const added = await adding.run(() => ok(api.POST('/api/v1/libraries', { body })));
		if (added) await goto('/activity');
	}
</script>

<svelte:head><title>Libraries – {instance.name}</title></svelte:head>
<h1 class="title-page">Libraries</h1>

{#if !data.system.ffmpeg_available}
	<div class="mt-4">
		<Notice>
			FFmpeg isn't installed on the server, so audiobooks can't be scanned. Ebooks still work.
		</Notice>
	</div>
{/if}

{#each data.libraries as library (library.id)}
	<LibraryCard {library} storage={data.storage} refresh={invalidateAll} />
{/each}

<section class="mt-8">
	<h2 class="title-section">Add a library</h2>
	<p class="mt-2 text-soft">
		{data.libraries.length === 0
			? 'Shelfphonic reads files where they are and never changes them.'
			: `You have ${count(data.libraries.length, 'library', 'libraries')}. Use another to control who sees what.`}
	</p>
	<form class="mt-4 flex max-w-md flex-col gap-4" onsubmit={add}>
		<Field label="Name" placeholder="Audiobooks" bind:value={name} maxlength={80} required />
		<fieldset class="flex flex-wrap gap-x-6">
			<legend class="font-medium">Where are the files?</legend>
			<label class="flex min-h-11 items-center gap-2">
				<input type="radio" value="folder" bind:group={place} />
				On this server
			</label>
			<label class="flex min-h-11 items-center gap-2">
				<input type="radio" value="bucket" bind:group={place} />
				In an S3 bucket
			</label>
			<label class="flex min-h-11 items-center gap-2">
				<input type="radio" value="webdav" bind:group={place} />
				On a WebDAV server
			</label>
			{#if data.storage.length > 0}
				<label class="flex min-h-11 items-center gap-2">
					<input type="radio" value="plugin" bind:group={place} />
					From a storage plugin
				</label>
			{/if}
		</fieldset>
		{#if place === 'folder'}
			<Field
				label="Folder"
				hint="The full path on the server. In Docker, the path inside the container, such as /media/audiobooks."
				bind:value={path}
				autocapitalize="none"
				spellcheck={false}
				required
			/>
		{:else if place === 'bucket'}
			<BucketFields bind:bucket />
		{:else if place === 'webdav'}
			<WebDavFields bind:folder={webdav} />
		{:else}
			<PluginFolderFields plugins={data.storage} bind:chosen={plugin} id="new" />
		{/if}
		{#if adding.error}<Notice>{adding.error}</Notice>{/if}
		<button class="button button-main self-start" disabled={adding.busy}>Add and scan</button>
	</form>
</section>

<LookupSetting sources={data.lookup.sources} />

<RatingSuggestions />
