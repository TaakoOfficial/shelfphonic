<script lang="ts">
	import { goto } from '$app/navigation';
	import { api, ok, type Library, type Plugin } from '#lib/api/client.ts';
	import BucketFields from '#lib/components/BucketFields.svelte';
	import Confirm from '#lib/components/Confirm.svelte';
	import Field from '#lib/components/Field.svelte';
	import Notice from '#lib/components/Notice.svelte';
	import PluginFolderFields from '#lib/components/PluginFolderFields.svelte';
	import WebDavFields from '#lib/components/WebDavFields.svelte';
	import { count, when } from '#lib/format.ts';
	import { Task } from '#lib/task.svelte.ts';

	interface Props {
		library: Library;
		/** The storage plugins that are on. */
		storage: Plugin[];
		refresh: () => Promise<void>;
	}
	let { library, storage, refresh }: Props = $props();
	let pluginFolder = $state({ plugin: '', folder: '' });
	const params = $derived({ path: { id: library.id } });
	const task = new Task();
	let folder = $state('');
	const empty = () => ({
		endpoint: '',
		region: '',
		bucket: '',
		prefix: '',
		access_key: '',
		secret_key: ''
	});
	let bucket = $state(empty());
	/** The bucket whose keys are being replaced, or ''. */
	let rekeying = $state('');
	let keys = $state({ access_key: '', secret_key: '' });
	const emptyWebDav = () => ({ address: '', username: '', password: '' });
	let webdav = $state(emptyWebDav());
	/** The WebDAV folder whose sign-in is being replaced, or ''. */
	let signingIn = $state('');
	let login = $state({ username: '', password: '' });
	let confirmDelete: Confirm;
	let confirmPurge: Confirm;
	let confirmFolder: Confirm;
	let doomed = $state({ id: '', path: '' });

	const scan = (full: boolean) =>
		task.run(async () => {
			await ok(api.POST('/api/v1/libraries/{id}/scan', { params, body: { full } }));
			await goto('/activity');
		});
	const schedule = (minutes: number) =>
		task.run(async () => {
			await ok(
				api.PATCH('/api/v1/libraries/{id}', { params, body: { scan_interval_minutes: minutes } })
			);
			await refresh();
		}, 'Schedule saved.');
	function addFolder(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			await ok(api.POST('/api/v1/libraries/{id}/locations', { params, body: { path: folder } }));
			await goto('/activity');
		});
	}
	function addBucket(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			await ok(api.POST('/api/v1/libraries/{id}/s3', { params, body: bucket }));
			bucket = empty();
			await goto('/activity');
		});
	}
	function startRekeying(location: string) {
		keys = { access_key: '', secret_key: '' };
		rekeying = rekeying === location ? '' : location;
	}
	function replaceKeys(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			const path = { id: library.id, location_id: rekeying };
			await ok(
				api.PUT('/api/v1/libraries/{id}/locations/{location_id}/keys', {
					params: { path },
					body: keys
				})
			);
			rekeying = '';
			await goto('/activity');
		});
	}
	function addWebDav(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			await ok(api.POST('/api/v1/libraries/{id}/webdav', { params, body: webdav }));
			webdav = emptyWebDav();
			await goto('/activity');
		});
	}
	function addPluginFolder(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			await ok(api.POST('/api/v1/libraries/{id}/plugin-folder', { params, body: pluginFolder }));
			pluginFolder = { plugin: '', folder: '' };
			await goto('/activity');
		});
	}
	function startSigningIn(location: string) {
		login = { username: '', password: '' };
		signingIn = signingIn === location ? '' : location;
	}
	function replaceLogin(event: SubmitEvent) {
		event.preventDefault();
		void task.run(async () => {
			const path = { id: library.id, location_id: signingIn };
			await ok(
				api.PUT('/api/v1/libraries/{id}/locations/{location_id}/login', {
					params: { path },
					body: login
				})
			);
			signingIn = '';
			await goto('/activity');
		});
	}
	const minutes = (seconds: number) => count(Math.max(1, Math.ceil(seconds / 60)), 'minute');
	const removeFolder = () =>
		task.run(async () => {
			const path = { id: library.id, location_id: doomed.id };
			await ok(api.DELETE('/api/v1/libraries/{id}/locations/{location_id}', { params: { path } }));
			await refresh();
		}, 'Folder removed.');
	const purge = () =>
		task.run(async () => {
			await ok(api.DELETE('/api/v1/libraries/{id}/missing', { params }));
			await refresh();
		}, 'Missing books forgotten.');
	const remove = () =>
		task.run(async () => {
			await ok(api.DELETE('/api/v1/libraries/{id}', { params }));
			await refresh();
		});

	const INTERVALS: [number, string][] = [
		[0, 'Only when I ask'],
		[60, 'Every hour'],
		[360, 'Every 6 hours'],
		[1440, 'Every day'],
		[10080, 'Every week']
	];
	const interval = $derived(library.scan_interval_minutes ?? 0);
</script>

<section class="mt-6 border-b border-line pb-8">
	<div class="flex flex-wrap items-start justify-between gap-3">
		<div>
			<h2 class="title-section">{library.name}</h2>
			<p class="text-soft">
				{count(library.work_count, 'book')}{library.last_scan_at
					? `, scanned ${when(library.last_scan_at)}`
					: ', not fully scanned yet'}
			</p>
		</div>
		<button class="button" onclick={() => scan(false)} disabled={task.busy}>Scan now</button>
	</div>

	{#if library.missing_count > 0}
		<p class="mt-3 text-warn">
			{count(library.missing_count, 'book')}
			{library.missing_count === 1 ? 'has' : 'have'} missing files.
			<a class="underline" href="/library?library={library.id}&missing=1">See which</a>
		</p>
	{/if}

	<ul class="mt-4" aria-label="Folders in {library.name}">
		{#each library.locations as location (location.id)}
			<li
				class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t border-line py-2"
			>
				<span class="min-w-0 flex-1">
					<span class="break-all">{location.path}</span>
					{#if location.left_alone}
						<span class="block text-sm text-danger">
							Keeps failing: {location.left_alone.reason}. It is left alone and tried again in about
							{minutes(location.left_alone.retry_in_seconds)}. Its books are kept. “Scan now” tries
							at once.
						</span>
					{:else if location.status === 'offline'}
						<span class="block text-sm text-danger">Can't be read: {location.last_error}</span>
					{/if}
				</span>
				{#if location.kind === 's3'}
					<button
						class="button shrink-0"
						disabled={task.busy}
						aria-expanded={rekeying === location.id}
						onclick={() => startRekeying(location.id)}
					>
						Change keys
					</button>
				{:else if location.kind === 'webdav'}
					<button
						class="button shrink-0"
						disabled={task.busy}
						aria-expanded={signingIn === location.id}
						onclick={() => startSigningIn(location.id)}
					>
						Change sign-in
					</button>
				{/if}
				{#if library.locations.length > 1}
					<button
						class="button shrink-0"
						disabled={task.busy}
						onclick={() => {
							doomed = location;
							confirmFolder.open();
						}}
					>
						Remove
					</button>
				{/if}
				{#if rekeying === location.id}
					<form class="flex w-full max-w-md flex-col gap-3" onsubmit={replaceKeys}>
						<Field
							label="New access key"
							bind:value={keys.access_key}
							autocomplete="off"
							autocapitalize="none"
							spellcheck={false}
							required
						/>
						<Field
							label="New secret key"
							type="password"
							bind:value={keys.secret_key}
							autocomplete="off"
							required
						/>
						<button class="button button-main self-start" disabled={task.busy}>
							Save keys and scan
						</button>
					</form>
				{/if}
				{#if signingIn === location.id}
					<form class="flex w-full max-w-md flex-col gap-3" onsubmit={replaceLogin}>
						<Field
							label="New user name"
							bind:value={login.username}
							autocomplete="off"
							autocapitalize="none"
							spellcheck={false}
						/>
						<Field
							label="New password"
							type="password"
							bind:value={login.password}
							autocomplete="off"
						/>
						<button class="button button-main self-start" disabled={task.busy}>
							Save sign-in and scan
						</button>
					</form>
				{/if}
			</li>
		{/each}
	</ul>

	<details class="mt-2">
		<summary class="cursor-pointer py-2 font-medium">Options</summary>
		<div class="mt-2 flex flex-col gap-6">
			<form class="flex items-end gap-3" onsubmit={addFolder}>
				<div class="grow">
					<Field label="Add another folder" bind:value={folder} spellcheck={false} required />
				</div>
				<button class="button" disabled={task.busy}>Add and scan</button>
			</form>
			<details>
				<summary class="cursor-pointer py-2 font-medium">Add a folder in an S3 bucket</summary>
				<form class="mt-2 flex max-w-md flex-col gap-4" onsubmit={addBucket}>
					<BucketFields bind:bucket />
					<button class="button self-start" disabled={task.busy}>Add bucket and scan</button>
				</form>
			</details>
			<details>
				<summary class="cursor-pointer py-2 font-medium">Add a folder on a WebDAV server</summary>
				<form class="mt-2 flex max-w-md flex-col gap-4" onsubmit={addWebDav}>
					<WebDavFields bind:folder={webdav} />
					<button class="button self-start" disabled={task.busy}>Add WebDAV folder and scan</button>
				</form>
			</details>
			{#if storage.length > 0}
				<details>
					<summary class="cursor-pointer py-2 font-medium">
						Add a folder from a storage plugin
					</summary>
					<form class="mt-2 flex max-w-md flex-col gap-4" onsubmit={addPluginFolder}>
						<PluginFolderFields plugins={storage} bind:chosen={pluginFolder} id={library.id} />
						<button class="button self-start" disabled={task.busy}>
							Add plugin folder and scan
						</button>
					</form>
				</details>
			{/if}
			<div class="flex flex-col gap-1.5">
				<label class="font-medium" for="interval-{library.id}">Look for changes</label>
				<select
					id="interval-{library.id}"
					class="field max-w-xs"
					value={interval}
					onchange={(e) => schedule(Number(e.currentTarget.value))}
				>
					{#each INTERVALS as [minutes, label] (minutes)}
						<option value={minutes}>{label}</option>
					{/each}
					{#if !INTERVALS.some(([m]) => m === interval)}
						<option value={interval}>Every {interval} minutes</option>
					{/if}
				</select>
			</div>
			<div class="flex flex-wrap gap-3">
				<button class="button" onclick={() => scan(true)} disabled={task.busy}>
					Read every file again
				</button>
				{#if library.missing_count > 0}
					<button
						class="button button-danger"
						onclick={() => confirmPurge.open()}
						disabled={task.busy}
					>
						Forget missing books
					</button>
				{/if}
				<button
					class="button button-danger"
					onclick={() => confirmDelete.open()}
					disabled={task.busy}
				>
					Delete library
				</button>
			</div>
		</div>
	</details>
	{#if task.error}<div class="mt-4"><Notice>{task.error}</Notice></div>{/if}
	{#if task.done}<div class="mt-4"><Notice tone="done">{task.done}</Notice></div>{/if}
</section>

<Confirm
	bind:this={confirmDelete}
	title="Delete {library.name}?"
	body="Everything Shelfphonic knows about these books is lost, including your edits. The files themselves stay where they are."
	action="Delete library"
	onconfirm={remove}
/>
<Confirm
	bind:this={confirmPurge}
	title="Forget missing books?"
	body="Books whose files are gone will be removed, including your edits to them. If the files come back, they will be scanned as new."
	action="Forget missing books"
	onconfirm={purge}
/>
<Confirm
	bind:this={confirmFolder}
	title="Remove this folder?"
	body="Books in {doomed.path} leave the library, including your edits to them. The files themselves stay where they are."
	action="Remove folder"
	onconfirm={removeFolder}
/>
