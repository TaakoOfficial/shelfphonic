<script lang="ts">
	import { instance } from '#lib/instance.svelte.ts';
	import { api, messageOf, ok } from '#lib/api/client.ts';
	import Notice from '#lib/components/Notice.svelte';
	import {
		latency,
		percent,
		playbackDetails,
		rate,
		share,
		size,
		sourceName,
		UNMEASURED,
		uptime
	} from '#lib/dashboard.ts';
	import { count, when } from '#lib/format.ts';
	import Facts from './Facts.svelte';
	import Plan from './Plan.svelte';
	import Failures from './Failures.svelte';

	let { data } = $props();

	// Replaced by each new answer, and kept while the server can't be reached.
	let report = $derived(data.report);
	let problem = $state('');
	$effect(() => {
		let asking = false;
		const timer = setInterval(async () => {
			if (asking || document.visibilityState !== 'visible') return;
			asking = true;
			try {
				report = await ok(api.GET('/api/v1/dashboard'));
				problem = '';
			} catch (error) {
				problem = messageOf(error);
			}
			asking = false;
		}, 5000);
		return () => clearInterval(timer);
	});

	const STATES = {
		reachable: 'Reachable',
		unreachable: "Can't be reached",
		resting: 'Left alone after failing',
		no_answer: 'No answer within 5 seconds'
	};

	const bandwidth = $derived.by((): [string, string][] => {
		const b = report.bandwidth;
		const kept = report.history_days;
		const facts: [string, string][] = [
			['Now', rate(b.now)],
			['Peak since start', rate(b.peak)],
			['Sent since start', size(b.sent_bytes)]
		];
		if (kept > 0) {
			facts.push(
				[
					`Peak, last ${count(kept, 'day')}`,
					b.kept_peak == null ? 'Nothing recorded yet' : rate(b.kept_peak)
				],
				[
					`Sent, last ${count(kept, 'day')}`,
					b.kept_sent_bytes == null ? 'Nothing recorded yet' : size(b.kept_sent_bytes)
				]
			);
		}
		return facts;
	});

	const machine = $derived.by((): [string, string][] => {
		const m = report.machine;
		const memory =
			m.memory_used_bytes != null && m.memory_total_bytes != null
				? `${size(m.memory_used_bytes)} of ${size(m.memory_total_bytes)}`
				: UNMEASURED;
		const container: [string, string][] = [];
		if (m.container_processors != null) {
			const limit = m.container_processors.toLocaleString(undefined, { maximumFractionDigits: 2 });
			container.push(['Container CPU limit', `${limit} processors`]);
		}
		if (m.container_memory_limit_bytes != null) {
			const limit = size(m.container_memory_limit_bytes);
			container.push([
				'Container memory',
				m.container_memory_used_bytes == null
					? `Limited to ${limit}`
					: `${size(m.container_memory_used_bytes)} of ${limit}`
			]);
		}
		return [
			['Uptime', uptime(report.uptime_seconds)],
			['Version', report.version],
			[m.processors ? `CPU, ${count(m.processors, 'processor')}` : 'CPU', percent(m.cpu_percent)],
			['Memory', memory],
			['Server CPU, of one processor', percent(m.server_cpu_percent)],
			['Server memory', size(m.server_memory_bytes)],
			...container
		];
	});

	const cache = $derived.by((): [string, string][] => {
		const c = report.cache;
		const lookups = c.hits + c.misses;
		return [
			['Size', `${size(c.used_bytes)} of ${size(c.limit_bytes)}`],
			['Copies', c.copies.toLocaleString()],
			[
				'Hit rate',
				lookups === 0
					? 'No lookups yet'
					: `${percent(share(c.hits, lookups))} of ${count(lookups, 'lookup')}`
			]
		];
	});

	const database = $derived.by((): [string, string][] => {
		const d = report.database;
		// PostgreSQL manages its own files, and says only how large the database is.
		const files: [string, string][] =
			d.engine === 'sqlite'
				? [
						['Write-ahead log', size(d.wal_bytes)],
						['Free inside the file', size(d.free_bytes)]
					]
				: [];
		return [
			['Engine', d.engine === 'sqlite' ? 'SQLite' : 'PostgreSQL'],
			['Reading', d.read_ms == null ? 'Failed' : latency(d.read_ms)],
			['Writing', d.write_ms == null ? 'Failed' : latency(d.write_ms)],
			['Size', size(d.bytes)],
			...files,
			[
				'Last scheduled backup',
				d.backup_interval_hours === 0
					? 'Schedule is off'
					: d.last_backup_at
						? when(d.last_backup_at)
						: 'None yet'
			]
		];
	});

	const work = $derived.by((): [string, string][] => {
		const w = report.work;
		const queue = (q: { waiting: number; failed: number }) =>
			`${q.waiting.toLocaleString()} waiting, ${q.failed.toLocaleString()} failed`;
		return [
			['Unfinished scans', w.scans.length.toLocaleString()],
			['Audio conversions', `${w.conversions} of ${w.conversions_limit}`],
			['Episode downloads', queue(w.episode_downloads)],
			['Free book downloads', queue(w.book_downloads)],
			['Book lookups running', w.lookups.toLocaleString()]
		];
	});
</script>

<svelte:head><title>Server – {instance.name}</title></svelte:head>

<div class="max-w-4xl">
	<h1 class="title-page">Server</h1>
	<p class="mt-1 text-soft">
		Measured on this server, as of {new Date(report.taken_at).toLocaleTimeString()}. Updates every
		few seconds.
	</p>
	{#if problem}<div class="mt-3"><Notice>{problem} These figures are old.</Notice></div>{/if}

	{#if data.plan.managed}<Plan plan={data.plan} />{/if}

	<section class="mt-6" aria-labelledby="playing">
		<h2 id="playing" class="title-section mb-2">Playing now</h2>
		{#if report.playing.length === 0}
			<p class="text-soft">Nothing is playing.</p>
		{:else}
			<ul class="grid gap-3">
				{#each report.playing as playback, i (i)}
					<li class="panel p-4">
						<h3 class="mb-2 font-semibold break-words">
							{playback.account}
							{#if playback.paused}<span class="font-normal text-soft">(paused)</span>{/if}
						</h3>
						<Facts facts={playbackDetails(playback)} />
					</li>
				{/each}
			</ul>
		{/if}
	</section>

	<section class="mt-8" aria-labelledby="bandwidth">
		<h2 id="bandwidth" class="title-section mb-2">Bandwidth sent</h2>
		<Facts facts={bandwidth} />
		<p class="mt-2 text-sm text-soft">
			Response bodies only, without headers or encryption, and nothing the server fetches.
			{#if report.bandwidth.interval_seconds}
				"Now" is the average of the last {Math.round(report.bandwidth.interval_seconds)} seconds.
			{/if}
		</p>
	</section>

	<section class="mt-8" aria-labelledby="machine">
		<h2 id="machine" class="title-section mb-2">Machine</h2>
		<Facts facts={machine} />
		<h3 class="mt-4 font-semibold">Disks</h3>
		{#if !report.disks}
			<p class="text-soft">Disk use is not measured: the system gave no answer.</p>
		{:else}
			<ul>
				{#each report.disks as disk, i (i)}
					<li class="border-b border-line py-2">
						<p class="break-words">{disk.holds.join(', ')}</p>
						<p class="text-sm text-soft">
							{disk.total_bytes != null && disk.free_bytes != null
								? `${size(disk.free_bytes)} free of ${size(disk.total_bytes)}`
								: UNMEASURED}
						</p>
					</li>
				{/each}
			</ul>
		{/if}
	</section>

	<section class="mt-8" aria-labelledby="storage">
		<h2 id="storage" class="title-section mb-2">Storage</h2>
		{#if report.storage.length === 0}
			<p class="text-soft">No library folders yet.</p>
		{:else}
			<ul>
				{#each report.storage as source (`${source.library} ${source.path}`)}
					<li class="border-b border-line py-2">
						<p class="break-words">{sourceName(source.kind, source.library)}</p>
						<p class="text-sm break-all text-soft">{source.path}</p>
						<p class={['text-sm', { 'text-danger': source.state !== 'reachable' }]}>
							{STATES[source.state]}{source.latency_ms == null
								? ''
								: `, answered in ${latency(source.latency_ms)}`}. Checked
							{new Date(source.checked_at).toLocaleTimeString()}.
						</p>
						{#if source.detail}<p class="text-sm break-all text-soft">{source.detail}</p>{/if}
					</li>
				{/each}
			</ul>
		{/if}
		<h3 class="mt-4 mb-1 font-semibold">Cache of remote files</h3>
		<Facts facts={cache} />
		<p class="mt-2 text-sm text-soft">
			Copies are kept for reading tags, converting and unpacking. Playing straight from storage does
			not go through them.
		</p>
	</section>

	{#if report.nodes.length > 0}
		<section class="mt-8" aria-labelledby="nodes">
			<h2 id="nodes" class="title-section mb-2">Streaming nodes</h2>
			<ul>
				{#each report.nodes as node (node.name)}
					<li class="border-b border-line py-2">
						<p class="break-words">{node.name}</p>
						<p class="text-sm break-all text-soft">{node.url}</p>
						<p class={['text-sm', { 'text-danger': !node.healthy }]}>
							{node.healthy ? 'Ready' : 'Not in use'}. {node.last_seen_at
								? `Last heard from at ${new Date(node.last_seen_at).toLocaleTimeString()}`
								: 'Not heard from since the server started'}.
						</p>
						<p class="text-sm text-soft">
							{count(node.transfers, 'transfer')} now{node.bytes_per_second == null
								? ''
								: ` at ${rate(node.bytes_per_second)}`}, {size(node.sent_bytes)} sent since start. Reads
							{count(node.folders, 'folder')}{node.transcodes
								? `, converts up to ${node.transcodes} at once`
								: ''}.
						</p>
					</li>
				{/each}
			</ul>
		</section>
	{/if}

	<section class="mt-8" aria-labelledby="work">
		<h2 id="work" class="title-section mb-2">Background work</h2>
		<Facts facts={work} />
		{#each [...report.work.scans, ...report.work.failed_scans] as job (job.id)}
			<p class="mt-2 break-words">
				<a class="link underline" href="/activity">{job.library_name}</a>:
				<span class={{ 'text-danger': job.state === 'failed' }}>
					scan {job.state}{job.error ? `. ${job.error}` : ''}
				</span>
			</p>
		{/each}
	</section>

	<section class="mt-8" aria-labelledby="database">
		<h2 id="database" class="title-section mb-2">Database</h2>
		<Facts facts={database} />
	</section>

	<section class="mt-8" aria-labelledby="stream-errors">
		<h2 id="stream-errors" class="title-section mb-2">Stream errors</h2>
		<Failures failures={report.stream_errors} none="No stream has failed." />
	</section>

	<section class="mt-8" aria-labelledby="failed">
		<h2 id="failed" class="title-section mb-2">Failed requests</h2>
		<p class="mb-2 text-soft tabular-nums">
			Since start: {count(report.requests.answered, 'request')} answered, {report.requests.refused.toLocaleString()}
			refused, {report.requests.failed.toLocaleString()} failed on the server.
		</p>
		<Failures failures={report.requests.recent} none="No request has failed." />
		<p class="mt-2 text-sm text-soft">
			{report.history_days > 0
				? `Kept for ${count(report.history_days, 'day')}.`
				: 'Kept in memory only, until the server restarts.'}
			Accounts, books and addresses are not recorded.
		</p>
	</section>
</div>
