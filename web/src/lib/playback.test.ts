/** The player as a whole, with stand-ins for the sound, the server and the outbox. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const sounds: Sound[] = [];
class Sound extends EventTarget {
	#src = '';
	currentTime = 0;
	readyState = 0;
	ended = false;
	preload = '';
	volume = 1;
	playbackRate = 1;
	defaultPlaybackRate = 1;
	constructor() {
		super();
		sounds.push(this);
	}
	get src() {
		return this.#src;
	}
	/** As a browser does, forgets what it knew of the file before. */
	set src(value: string) {
		this.#src = value;
		this.readyState = 0;
		this.currentTime = 0;
	}
	play = () => Promise.resolve();
	pause() {}
	load() {}
	hasAttribute = () => this.src !== '';
	removeAttribute = () => void (this.src = '');
}
const stored = new Map<string, string>();
vi.stubGlobal('localStorage', {
	getItem: (key: string) => stored.get(key) ?? null,
	setItem: (key: string, value: string) => void stored.set(key, value)
});
vi.stubGlobal('Audio', Sound);
vi.stubGlobal('document', Object.assign(new EventTarget(), { createElement: () => new Sound() }));
vi.stubGlobal('addEventListener', () => {});

const outbox = vi.hoisted(() => ({
	report: vi.fn(),
	played: vi.fn(),
	heard: vi.fn(),
	heardEpisode: vi.fn(),
	flush: vi.fn(),
	has: vi.fn(() => false),
	hasEpisode: vi.fn(() => false)
}));
vi.mock('#lib/outbox.ts', () => ({ outbox }));
const nextInSeries = vi.hoisted(() => vi.fn());
vi.mock('#lib/series.ts', () => ({ nextInSeries }));

/** How long ago, and how far in, each book was left. */
const places = new Map<string, { position_ms: number; ago: number }>();
const gone = new Set<string>();
function answer(path: string, id: string) {
	if (path !== '/api/v1/works/{id}') return { data: null, response: { ok: true } };
	if (gone.has(id)) return { error: {}, response: { ok: false, status: 404 } };
	const place = places.get(id);
	const progress = place && {
		position_ms: place.position_ms,
		finished: false,
		updated_at: Date.now() - place.ago
	};
	const edition = {
		id: `e-${id}`,
		kind: 'audiobook',
		status: 'present',
		narrators: [],
		chapters: [],
		duration_ms: 100_000,
		layout: 2,
		files: [
			id === 'wma'
				? {
						id: `f-${id}`,
						name: '1.wma',
						format: 'wma',
						duration_ms: 100_000,
						needs_conversion: true
					}
				: { id: `f-${id}`, name: '1.mp3', format: 'mp3', duration_ms: 100_000 }
		],
		progress
	};
	const work = { id, title: id, authors: [], series: [], cover: null, editions: [edition] };
	return { data: work, response: { ok: true } };
}
vi.mock('#lib/api/client.ts', async (original) => ({
	...(await original<object>()),
	api: {
		GET: (path: string, { params }: { params: { path: { id: string } } }) =>
			Promise.resolve(answer(path, params.path.id))
	}
}));

const { COUNTDOWN, player } = await import('./player.svelte.ts');
const { preferences } = await import('./preferences.svelte.ts');
const { queue } = await import('./queue.svelte.ts');
const { session } = await import('./session.svelte.ts');

const [speaker] = sounds as [Sound];
const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const saved = () => outbox.report.mock.lastCall as [string, number, boolean?, number?];
const pass = (time: number) => vi.advanceTimersByTimeAsync(time);

/** The browser reads the file, and playing reaches this many seconds into it. */
function hear(seconds?: number) {
	speaker.readyState = 1;
	speaker.dispatchEvent(new Event('loadedmetadata'));
	if (seconds !== undefined) speaker.currentTime = seconds;
	speaker.dispatchEvent(new Event('timeupdate'));
}
async function finish() {
	hear(100);
	speaker.dispatchEvent(new Event('ended'));
	await pass(0);
}

beforeEach(() => {
	vi.useFakeTimers();
	session.user = { id: 'me' } as NonNullable<typeof session.user>;
	preferences.setRewind(true);
	preferences.setSeries(true);
	queue.clear();
	places.clear();
	gone.clear();
	nextInSeries.mockReset().mockResolvedValue(null);
});
afterEach(() => {
	player.close();
	vi.clearAllMocks();
	vi.useRealTimers();
});

describe('a format no browser plays', () => {
	it('asks for it converted from the start, and again from wherever it jumps to', async () => {
		await player.open('wma');
		expect(speaker.src).toBe('/api/v1/files/f-wma/converted?start_ms=0');
		hear(5);
		player.seek(40_000);
		expect(speaker.src).toBe('/api/v1/files/f-wma/converted?start_ms=40000');
		hear(2);
		expect(player.position).toBe(42_000);
	});

	it('leaves other books as they are afterwards', async () => {
		await player.open('wma');
		await player.open('a');
		expect(speaker.src).toBe('/api/v1/files/f-a/stream');
	});
});

describe('stepping back', () => {
	it('steps back when a book left long ago is opened, without saving that', async () => {
		places.set('a', { position_ms: 60_000, ago: DAY });
		await player.open('a');
		expect(player.position).toBe(30_000);
		hear();
		player.pause();
		expect(saved()).toEqual(['e-a', 60_000, undefined, 2]);
	});

	it('saves as usual once the old place is passed', async () => {
		places.set('a', { position_ms: 60_000, ago: DAY });
		await player.open('a');
		hear(45);
		player.pause();
		expect(saved()[1]).toBe(60_000);
		player.play();
		hear(72);
		player.pause();
		expect(saved()[1]).toBe(72_000);
	});

	it('counts each pause from the place reached, so steps do not add up', async () => {
		places.set('a', { position_ms: 60_000, ago: DAY });
		await player.open('a');
		hear();
		for (let i = 0; i < 3; i++) {
			player.pause();
			await pass(2 * MINUTE);
			player.play();
		}
		expect(player.position).toBe(30_000);
		expect(saved()[1]).toBe(60_000);
	});

	it('steps back after a pause, but not before the start', async () => {
		await player.open('a');
		hear(3);
		player.pause();
		await pass(11 * MINUTE);
		player.play();
		expect(player.position).toBe(0);
		player.pause();
		expect(saved()[1]).toBe(3000);
	});

	it('keeps the place the listener chooses', async () => {
		places.set('a', { position_ms: 60_000, ago: DAY });
		await player.open('a');
		hear();
		player.seek(10_000);
		expect(saved()[1]).toBe(10_000);
		player.pause();
		await pass(2 * MINUTE);
		player.seek(50_000);
		player.play();
		expect(player.position).toBe(50_000);
	});

	it('can be switched off', async () => {
		preferences.setRewind(false);
		places.set('a', { position_ms: 60_000, ago: DAY });
		await player.open('a');
		expect(player.position).toBe(60_000);
	});

	it('ignores a pause key while paused, so that nothing old is saved as new', async () => {
		await player.open('a');
		hear(20);
		player.pause();
		outbox.report.mockClear();
		await pass(DAY);
		player.pause();
		expect(outbox.report).not.toHaveBeenCalled();
	});
});

describe('what plays next', () => {
	const item = (id: string) => ({
		kind: 'audiobook' as const,
		id: `e-${id}`,
		page: id,
		title: id,
		by: ''
	});
	const following = { work: 'b', edition: 'e-b', title: 'b', series: 'S', sequence: '2' };

	it('takes the queue before the series, and empties it as it goes', async () => {
		queue.add(item('q'));
		nextInSeries.mockResolvedValue(following);
		await player.open('a');
		await finish();
		expect(saved()).toEqual(['e-a', 100_000, true, 2]);
		expect(player.work?.id).toBe('q');
		expect(queue.items).toEqual([]);
		expect(nextInSeries).not.toHaveBeenCalled();
	});

	it('takes off what has gone and says so', async () => {
		queue.add(item('lost'));
		queue.add(item('q'));
		gone.add('lost');
		await player.open('a');
		await finish();
		expect(player.work?.id).toBe('q');
		expect(player.note).toContain('lost');
		expect(queue.items).toEqual([]);
	});

	it('announces the next of a series before starting it', async () => {
		nextInSeries.mockResolvedValue(following);
		await player.open('a');
		await finish();
		expect(player.upNext).toEqual(following);
		expect(player.work?.id).toBe('a');
		await pass(COUNTDOWN * 1000);
		expect(player.work?.id).toBe('b');
		expect(player.upNext).toBeNull();
	});

	it('starts nothing that was called off, or when switched off', async () => {
		nextInSeries.mockResolvedValue(following);
		await player.open('a');
		await finish();
		player.stay();
		await pass(COUNTDOWN * 2000);
		expect(player.work?.id).toBe('a');

		preferences.setSeries(false);
		nextInSeries.mockClear();
		player.play();
		await finish();
		expect(nextInSeries).not.toHaveBeenCalled();
	});

	it('plays a list to its end and no further', async () => {
		nextInSeries.mockResolvedValue(following);
		const list = [
			{ work: 'a', edition: 'e-a' },
			{ work: 'c', edition: 'e-c' }
		];
		await player.open('a', 'e-a', undefined, list);
		queue.add(item('q'));
		await finish();
		expect(player.work?.id).toBe('q');
		await finish();
		expect(player.work?.id).toBe('c');
		await finish();
		expect(player.upNext).toBeNull();
		expect(nextInSeries).not.toHaveBeenCalled();
	});

	it('starts nothing when the slider is moved to the end while paused', async () => {
		queue.add(item('q'));
		await player.open('a');
		hear(5);
		player.pause();
		await finish();
		expect(player.work?.id).toBe('a');
		expect(queue.items).toHaveLength(1);
	});

	it('stops at the end of the chapter when the sleep timer says so', async () => {
		queue.add(item('q'));
		await player.open('a');
		player.sleep = 'chapter';
		await finish();
		expect(player.work?.id).toBe('a');
	});
});
