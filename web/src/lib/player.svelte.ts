import { instance } from '#lib/instance.svelte.ts';
import {
	api,
	ApiError,
	messageOf,
	ok,
	toError,
	unreachable,
	type Chapter,
	type Edition,
	type EpisodeDetail,
	type ListDetail,
	type Progress,
	type WorkDetail
} from '#lib/api/client.ts';
import { localDay, names } from '#lib/format.ts';
import { keptEpisode, keptWork } from '#lib/offline/fallback.ts';
import { outbox } from '#lib/outbox.ts';
import { preferences } from '#lib/preferences.svelte.ts';
import { queue } from '#lib/queue.svelte.ts';
import { rewindFor } from '#lib/rewind.ts';
import { nextInSeries, type UpNext } from '#lib/series.ts';
import { session } from '#lib/session.svelte.ts';

const SAVE_EVERY = 10_000;
/** How often the server is told that this is still playing. */
const HOLD_EVERY = 30_000;
/** A break this long ends one entry in the listening history and begins another. */
const NEW_STRETCH_AFTER = 10 * 60_000;
/** After a pause this long, another device may have moved on. */
const RECHECK_AFTER = 60_000;
export const BACK = 15_000;
export const FORWARD = 30_000;
/** How long the next book of a series is announced before it starts, in seconds. */
export const COUNTDOWN = 10;
/** The speeds offered for anything that is heard. */
export const RATES = [0.75, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];

/** `gone` is for good: it was removed, or this account may no longer have it. */
type Opened = 'opened' | 'gone' | 'failed' | 'superseded';

const isGone = (error: unknown) => error instanceof ApiError && [403, 404].includes(error.status);

/** A random UUID. `crypto.randomUUID` is missing on plain HTTP, as on many home networks. */
export function uuid(): string {
	const bytes = crypto.getRandomValues(new Uint8Array(16));
	const hex = Array.from(bytes, (byte, i) => {
		if (i === 6) byte = (byte & 0x0f) | 0x40;
		if (i === 8) byte = (byte & 0x3f) | 0x80;
		return byte.toString(16).padStart(2, '0');
	}).join('');
	return hex.replace(/^(.{8})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4-');
}

interface Track {
	id: string;
	name: string;
	format: string;
	start: number;
	duration: number;
	/** No browser plays it as it is, so the server is asked for it converted from the start. */
	convert?: boolean;
}

/** The files that can be played, and where each begins in the whole recording. */
export function tracksOf(files: Edition['files']): Track[] {
	let start = 0;
	return files.flatMap(({ id, name, format, duration_ms: duration, needs_conversion: convert }) => {
		if (!duration) return [];
		start += duration;
		return [{ id, name, format, start: start - duration, duration, convert }];
	});
}

/** One book waiting its turn. */
export interface Queued {
	work: string;
	edition: string;
}

/** The books of a list that can be listened to, in order. */
export function queueOf(list: ListDetail): Queued[] {
	return list.entries
		.filter((e) => e.work.available && e.work.kinds.includes('audiobook'))
		.map((e) => ({ work: e.work.id, edition: e.edition_id }));
}

/** The index of the last entry that begins at or before the position. */
export function indexAt(starts: number[], position: number): number {
	return Math.max(
		0,
		starts.findLastIndex((start) => start <= position)
	);
}

function setting(name: string, fallback: number): number {
	return Number(localStorage.getItem(name)) || fallback;
}

const CANT_PLAY_EPISODE = "This browser can't play this episode.";

/** How long a playlist of segments says its recording is, in milliseconds. */
export function playlistLength(playlist: string): number {
	const seconds = [...playlist.matchAll(/^#EXTINF:([0-9.]+),/gm)].reduce(
		(sum, m) => sum + Number(m[1] ?? 0),
		0
	);
	return Math.round(seconds * 1000);
}

/**
 * Has the server measure an episode for converting, which also says whether it can.
 * Returns its length, or throws with the reason.
 */
async function measureForConverting(episodeId: string): Promise<number> {
	const response = await fetch(`/api/v1/episodes/${episodeId}/hls/output.m3u8`);
	if (!response.ok) throw toError(await response.json().catch(() => undefined), response.status);
	return playlistLength(await response.text());
}

/** Asks for one byte, to learn what the server says is wrong. */
async function whyNotStreaming(episodeId: string): Promise<string> {
	const stop = new AbortController();
	try {
		const response = await fetch(`/api/v1/episodes/${episodeId}/stream`, {
			headers: { range: 'bytes=0-0' },
			signal: stop.signal
		});
		if (response.ok) return CANT_PLAY_EPISODE;
		return toError(await response.json().catch(() => undefined), response.status).message;
	} catch {
		return "The server can't be reached. Check your connection and try again.";
	} finally {
		// The whole episode may be on its way; none of it is wanted.
		stop.abort();
	}
}

/** The one thing playing in this tab. All times are milliseconds in the whole recording. */
class Player {
	work = $state.raw<WorkDetail | null>(null);
	edition = $state.raw<Edition | null>(null);
	/** The podcast episode playing, instead of a book. */
	episode = $state.raw<EpisodeDetail | null>(null);
	/** An episode's length as the browser finds it, or 0 until it does. */
	#measured = $state(0);
	position = $state(0);
	playing = $state(false);
	loading = $state(false);
	error = $state('');
	/** The file to offer instead, when the browser cannot play it. */
	unplayable = $state.raw<Track | null>(null);
	rate = $state(setting('rate', 1));
	volume = $state(setting('volume', 1));
	/** A time to stop at, or the end of the chapter. */
	sleep = $state<number | 'chapter' | null>(null);

	#speaker = new Audio();
	#screen = document.createElement('video');
	/** The element in use: the speaker for sound, the screen for an episode that is video. */
	#audio: HTMLMediaElement = this.#speaker;
	/** A video is in the player. */
	watching = $state(false);
	#tracks: Track[] = [];
	#track = -1;
	/** Where to go once the browser knows the file, in seconds. */
	#pending: number | null = null;
	#savedAt = 0;
	#heldAt = 0;
	/** The server is told in the order things happened. */
	#told: Promise<void> = Promise.resolve();
	#pausedAt = 0;
	#known = 0;
	#retried = false;
	/** Asks the server to send this track itself, not by way of a streaming node. */
	#direct = false;
	/** True once this browser has failed to play the files as they are. */
	#converting = false;
	/** Where in the track a converted stream begins, in milliseconds. */
	#from = 0;
	#opening = 0;
	/** The entry in the listening history that playing now adds to. */
	#stretch: {
		id: string;
		/** The edition or episode. */
		of: string;
		day: string;
		start_ms: number;
		position_ms: number;
		listened_ms: number;
		layout?: number;
		began_at: number;
		at: number;
	} | null = null;
	/** When time spent listening was last counted. 0 while nothing is heard. */
	#countedAt = 0;
	/** The books of the list being played that are still to come. */
	#rest: Queued[] = [];
	/** Playing through a list, which stops at its end rather than going on to a series. */
	#listed = false;
	/** The next book of the series, announced and about to start. */
	upNext = $state.raw<UpNext | null>(null);
	/** Seconds until it does. */
	upNextIn = $state(0);
	#countdown: ReturnType<typeof setInterval> | undefined;
	/** Raised to drop a search for what comes next that is no longer wanted. */
	#continuing = 0;
	/** Something worth saying that is not about what is playing. */
	note = $state('');
	/**
	 * Where listening had got to before a step back. Until it is passed again, this is what is
	 * saved, so that stepping back never loses a place, and never adds up.
	 */
	#heardTo: number | null = null;
	/** When playing stopped. 0 if there is nothing to step back for. */
	#restingSince = 0;

	/** A book or an episode is in the player. */
	loaded = $derived(this.edition !== null || this.episode !== null);
	duration = $derived(
		this.episode
			? this.#measured || (this.episode.episode.duration_ms ?? 0)
			: (this.edition?.duration_ms ?? 0)
	);
	chapters = $derived<Chapter[]>(this.edition?.chapters ?? []);
	chapterIndex = $derived(
		indexAt(
			this.chapters.map((c) => c.start_ms),
			this.position
		)
	);
	chapter = $derived(this.chapters[this.chapterIndex]);

	/** For showing the video on the page. */
	get screen(): HTMLVideoElement {
		return this.#screen;
	}

	#use(video: boolean) {
		const next = video ? this.#screen : this.#speaker;
		const last = this.#audio;
		this.#audio = next;
		this.watching = video;
		// Put away only once it is no longer listened to.
		if (last !== next && last.hasAttribute('src')) {
			last.removeAttribute('src');
			last.load();
		}
	}

	#listen(audio: HTMLMediaElement) {
		// Only the element in use is listened to.
		const on = (name: keyof HTMLMediaElementEventMap, then: () => void) =>
			audio.addEventListener(name, () => audio === this.#audio && then());
		audio.preload = 'auto';
		audio.volume = this.volume;
		audio.defaultPlaybackRate = this.rate;
		on('loadedmetadata', () => {
			if (this.#pending !== null) audio.currentTime = this.#pending;
			this.#pending = null;
		});
		on('durationchange', () => this.#measure());
		on('timeupdate', () => this.#tick());
		on('waiting', () => {
			this.loading = true;
			this.#countedAt = 0;
		});
		on('playing', () => {
			this.loading = false;
			this.#retried = false;
			this.#countedAt = Date.now();
		});
		on('ended', () => this.#next());
		// Also when a headset or another app pauses it.
		on('pause', () => {
			if (!audio.ended && this.playing) this.pause();
		});
		on('error', () => void this.#recover());
	}

	constructor() {
		this.#screen.playsInline = true;
		this.#listen(this.#speaker);
		this.#listen(this.#screen);
		// Its own controls, which it has in full screen, can start it again.
		this.#screen.addEventListener('play', () => {
			if (this.#audio === this.#screen && !this.#screen.paused && !this.playing) this.play();
		});

		outbox.onSaved = (id, progress) => {
			if (id === this.#current()) this.#known = progress.updated_at;
		};
		addEventListener('online', () => void outbox.flush());
		addEventListener('pagehide', () => {
			if (this.playing) this.#save();
			// The page may be gone before anything queued is sent.
			const id = this.#current();
			if (id) void this.#release(id);
		});
		document.addEventListener('visibilitychange', () => {
			if (document.visibilityState === 'hidden' && this.playing) this.#save();
		});
		this.#mediaKeys();
	}

	/**
	 * Starts a book where the person left it, or at a given position. With a queue, the books
	 * after it play when it ends.
	 */
	async open(
		workId: string,
		editionId?: string,
		at?: number,
		list: Queued[] = []
	): Promise<Opened> {
		if (this.loaded && this.playing) this.pause();
		this.stay();
		const turn = ++this.#opening;
		const from = list.findIndex((q) => q.edition === editionId);
		this.#rest = from < 0 ? [] : list.slice(from + 1);
		this.#listed = list.length > 0;
		this.note = '';
		this.error = '';
		this.unplayable = null;
		this.loading = true;
		try {
			await outbox.flush();
			const work = await ok(
				api.GET('/api/v1/works/{id}', { params: { path: { id: workId } } })
			).catch(async (error: unknown) => {
				const kept = unreachable(error) && (await keptWork(workId, editionId, 'audiobook'));
				if (!kept) throw error;
				// Only what is on this device can be played.
				return { ...kept.work, editions: kept.work.editions.filter((e) => kept.ids.has(e.id)) };
			});
			if (turn !== this.#opening) return 'superseded';
			const wanted = editionId ?? work.progress?.edition_id;
			const playable = work.editions.filter(
				(e) => e.kind === 'audiobook' && e.status === 'present' && tracksOf(e.files).length > 0
			);
			const edition = playable.find((e) => e.id === wanted) ?? playable[0];
			if (!edition) throw new Error('This book has no audio that can be played.');
			this.#leave(edition.id);
			this.#use(false);
			this.episode = null;
			this.work = work;
			this.edition = edition;
			this.#stretch = null;
			this.#tracks = tracksOf(edition.files);
			this.#track = -1;
			this.#converting = false;
			this.#retried = false;
			this.sleep = null;
			const progress = edition.progress;
			this.#known = progress?.updated_at ?? 0;
			this.#pausedAt = 0;
			this.#restingSince = 0;
			this.#heardTo = null;
			this.#describe();
			const left = progress && !progress.finished ? progress : null;
			this.#go(at ?? left?.position_ms ?? 0);
			if (at === undefined && left) this.#rewind(left.updated_at);
			queue.remove(edition.id);
			this.play();
			return 'opened';
		} catch (error) {
			if (turn !== this.#opening) return 'superseded';
			this.loading = false;
			this.error = messageOf(error);
			return isGone(error) ? 'gone' : 'failed';
		}
	}

	/** Starts a podcast episode where the person left it. */
	async openEpisode(id: string): Promise<Opened> {
		if (this.loaded && this.playing) this.pause();
		this.stay();
		const turn = ++this.#opening;
		this.#rest = [];
		this.#listed = false;
		this.note = '';
		this.error = '';
		this.unplayable = null;
		this.loading = true;
		try {
			await outbox.flush();
			const found = await ok(api.GET('/api/v1/episodes/{id}', { params: { path: { id } } })).catch(
				async (error: unknown) => {
					const kept = unreachable(error) && (await keptEpisode(id));
					if (!kept) throw error;
					return kept;
				}
			);
			if (turn !== this.#opening) return 'superseded';
			const { progress, audio_type: format, title } = found.episode;
			this.#leave(id);
			this.#use(format.startsWith('video/'));
			this.work = this.edition = null;
			this.episode = found;
			this.#measured = 0;
			this.#stretch = null;
			// The length is unknown until the browser has seen the audio.
			this.#tracks = [{ id, name: title, format, start: 0, duration: Infinity }];
			this.#track = -1;
			this.#converting = false;
			this.#retried = false;
			this.sleep = null;
			this.#known = progress?.updated_at ?? 0;
			this.#pausedAt = 0;
			this.#restingSince = 0;
			this.#heardTo = null;
			this.#describe();
			const left = progress && !progress.finished ? progress : null;
			this.#go(left?.position_ms ?? 0);
			if (left) this.#rewind(left.updated_at);
			queue.remove(id);
			this.play();
			return 'opened';
		} catch (error) {
			if (turn !== this.#opening) return 'superseded';
			this.loading = false;
			this.error = messageOf(error);
			return isGone(error) ? 'gone' : 'failed';
		}
	}

	#current(): string | undefined {
		return this.episode?.episode.id ?? this.edition?.id;
	}

	#measure() {
		const seconds = this.#audio.duration;
		const track = this.#tracks[0];
		// A converted stream is only as long as what has arrived of it.
		if (this.#converting || !this.episode || !track || !Number.isFinite(seconds) || seconds <= 0)
			return;
		this.#measured = track.duration = Math.round(seconds * 1000);
		this.#tellPosition();
	}

	play() {
		if (!this.loaded) return;
		this.stay();
		this.error = '';
		this.unplayable = null;
		// A feed's word for how long an episode is can't be trusted with this.
		const end = this.episode ? this.#measured : this.duration;
		const ended = end > 0 && this.position >= end;
		if (ended) this.#heardTo = null;
		if (ended || this.#track < 0) this.#go(ended ? 0 : this.position);
		if (!ended) this.#rewind(this.#restingSince);
		this.#restingSince = 0;
		// Saving at once would send this device's place before another's newer one is heard of.
		this.#savedAt = Date.now();
		if (this.#pausedAt && Date.now() - this.#pausedAt > RECHECK_AFTER) void this.#catchUp();
		this.playing = true;
		this.#start();
		this.#hold(true);
	}

	pause() {
		// A pause key pressed while paused must not save an old place as the newest.
		if (!this.playing) return;
		this.playing = false;
		this.loading = false;
		this.#countedAt = 0;
		this.#pausedAt = this.#restingSince = Date.now();
		if (typeof this.sleep === 'number') this.sleep = null;
		this.#audio.pause();
		this.#save();
		this.#hold(false);
	}

	toggle() {
		if (this.playing) this.pause();
		else this.play();
	}

	seek(position: number) {
		this.stay();
		// A place the listener chose is the one to keep, and to play from.
		this.#heardTo = null;
		this.#restingSince = 0;
		this.#go(position);
		if (this.playing) this.#start();
		this.#save();
	}

	skip(by: number) {
		this.seek(this.position + by);
	}

	nextChapter() {
		const next = this.chapters[this.chapterIndex + 1];
		if (next) this.seek(next.start_ms);
	}

	/** Back to the start of this chapter, or to the previous one if it has just begun. */
	previousChapter() {
		const begun = this.position - (this.chapter?.start_ms ?? 0) < 3000;
		const target = begun ? this.chapters[this.chapterIndex - 1] : this.chapter;
		this.seek(target?.start_ms ?? 0);
	}

	setRate(rate: number) {
		this.rate = rate;
		for (const element of [this.#speaker, this.#screen]) {
			element.defaultPlaybackRate = element.playbackRate = rate;
		}
		localStorage.setItem('rate', String(rate));
		this.#tellPosition();
	}

	setVolume(volume: number) {
		this.volume = this.#speaker.volume = this.#screen.volume = volume;
		localStorage.setItem('volume', String(volume));
	}

	/** Puts the player away. */
	close() {
		if (this.playing) this.pause();
		this.stay();
		this.#opening++;
		this.#leave();
		this.#audio.removeAttribute('src');
		this.#audio.load();
		this.#use(false);
		this.#rest = [];
		this.#listed = false;
		this.#heardTo = null;
		this.#restingSince = 0;
		this.note = '';
		this.work = this.edition = this.unplayable = null;
		this.episode = null;
		this.#stretch = null;
		this.#track = -1;
		this.error = '';
		if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
	}

	/** Steps back, by how long it is since `since`. */
	#rewind(since: number) {
		if (!preferences.rewind || !since) return;
		const by = rewindFor(Date.now() - since);
		const heard = this.#heardTo ?? this.position;
		const to = Math.max(Math.min(this.position, heard - by), 0);
		if (!by || to >= this.position) return;
		this.#go(to);
		this.#heardTo = heard;
	}

	#go(position: number) {
		const end = this.episode ? this.#measured || Infinity : this.duration;
		const target = Math.min(Math.max(position, 0), end);
		const index = indexAt(
			this.#tracks.map((t) => t.start),
			target
		);
		const track = this.#tracks[index];
		if (!track) return;
		// There is nothing to convert at the very end, so a jump there plays the last second.
		const last = this.#converts(track) ? Math.max(track.duration - 1000, 0) : track.duration;
		const offset = Math.min(target - track.start, last) / 1000;
		// A converted stream can't be sought in: a new one is asked for from there.
		if (index !== this.#track || this.#converts(track)) {
			if (index !== this.#track) this.#direct = false;
			this.#track = index;
			this.#load(track, offset);
		} else if (this.#audio.readyState === 0) this.#pending = offset;
		else this.#audio.currentTime = offset;
		this.position = target;
		this.#tellPosition();
	}

	/** Whether what plays for this track is converted: always, or since the browser refused. */
	#converts(track: Track): boolean {
		return this.#converting || !!track.convert;
	}

	#load(track: Track, offset: number) {
		this.#countedAt = 0;
		if (this.#converts(track)) {
			this.#from = Math.round(offset * 1000);
			this.#pending = null;
			const kind = this.episode ? 'episodes' : 'files';
			this.#audio.src = `/api/v1/${kind}/${track.id}/converted?start_ms=${this.#from}${this.#direct ? '&direct=true' : ''}`;
		} else {
			this.#from = 0;
			this.#pending = offset;
			this.#audio.src = this.episode
				? `/api/v1/episodes/${track.id}/stream`
				: `/api/v1/files/${track.id}/stream${this.#direct ? '?direct=true' : ''}`;
		}
	}

	#start() {
		this.#audio.play().catch((error: unknown) => {
			// Some browsers want a second press, because opening the book took a moment.
			if (error instanceof DOMException && error.name === 'NotAllowedError') {
				this.playing = false;
				this.loading = false;
			}
		});
	}

	#tick() {
		const track = this.#tracks[this.#track];
		if (!track || this.#pending !== null || !this.playing) return;
		const chapter = this.chapterIndex;
		const heard = this.#from + this.#audio.currentTime * 1000;
		this.position = track.start + Math.min(heard, track.duration);
		this.#count();
		const slept =
			this.sleep === 'chapter'
				? // Not for a chapter's end that is being heard a second time after a step back.
					this.chapterIndex === chapter + 1 && this.#heardTo === null
				: this.sleep !== null && Date.now() >= this.sleep;
		if (this.#heardTo !== null && this.position >= this.#heardTo) this.#heardTo = null;
		if (slept) {
			this.sleep = null;
			this.pause();
		} else if (Date.now() - this.#savedAt > SAVE_EVERY) {
			this.#save();
			this.#tellPosition();
		}
		if (this.playing && Date.now() - this.#heldAt > HOLD_EVERY) this.#hold(true);
	}

	#next() {
		// A converted stream also ends when the server gives up on it: after a long pause, or
		// when converting fails. That must never count as having heard the rest.
		const track = this.#tracks[this.#track];
		const short = track && this.position < track.start + track.duration - 5000;
		if (track && this.#converts(track) && short) {
			// Carry on from here, unless this attempt got nowhere.
			if (this.#audio.currentTime > 1) {
				this.#go(this.position);
				this.#start();
			} else this.#giveUp(track);
			return;
		}
		const next = this.#tracks[this.#track + 1];
		if (next) {
			const stop =
				this.sleep === 'chapter' &&
				(this.#heardTo === null || next.start >= this.#heardTo) &&
				this.chapters.some((c) => c.start_ms === next.start);
			this.#go(next.start);
			if (stop) {
				this.sleep = null;
				this.pause();
			} else this.#start();
			return;
		}
		// An episode that stops well short of its length was cut off on the way.
		if (this.episode && this.#measured && this.position < this.#measured - 5000) {
			this.#save();
			this.#stop('The episode stopped before its end. Press play to try again.');
			return;
		}
		const listening = this.playing;
		this.playing = false;
		if (this.duration) this.position = this.episode ? this.#measured : this.duration;
		this.#heardTo = null;
		this.#restingSince = 0;
		this.#save(true);
		this.#hold(false);
		// Reaching the end by moving the slider while paused starts nothing.
		if (listening) void this.#carryOn();
	}

	/** After something finishes: the queue, then the rest of a list, then the series. */
	async #carryOn() {
		const sleep = this.sleep;
		if (sleep === 'chapter') {
			this.sleep = null;
			return;
		}
		if (sleep !== null && Date.now() >= sleep) return;
		if (queue.items.length > 0) return this.playNext();
		const next = this.#rest[0];
		if (next) {
			const opened = await this.open(next.work, next.edition, undefined, this.#rest);
			// A timer set for the night carries on into the next book.
			if (opened === 'opened') this.sleep = sleep;
			return;
		}
		if (!this.#listed && preferences.series) await this.#announce();
	}

	/** Starts the first thing in the queue, taking off what is no longer there. */
	async playNext() {
		const { sleep } = this;
		const rest = this.#rest;
		const listed = this.#listed;
		const gone: string[] = [];
		for (const item of queue.items) {
			const opened = await (item.kind === 'episode'
				? this.openEpisode(item.id)
				: this.open(item.page, item.id));
			if (opened === 'superseded') return;
			// The list being played carries on after what was lined up.
			this.#rest = rest;
			this.#listed = listed;
			if (opened === 'failed') break;
			queue.remove(item.id);
			if (opened === 'gone') {
				gone.push(item.title);
				continue;
			}
			this.sleep = typeof sleep === 'number' && sleep <= Date.now() ? null : sleep;
			break;
		}
		if (gone.length > 0) {
			this.note = `No longer available, so taken off the queue: ${gone.join(', ')}.`;
		}
	}

	async #announce() {
		const { work, edition } = this;
		if (!work || !edition) return;
		const turn = ++this.#continuing;
		const narrators = edition.narrators.map((n) => n.id);
		// Nothing to say if it can't be looked up; the book has ended either way.
		const found = await nextInSeries(work, narrators).catch(() => null);
		if (turn !== this.#continuing || !found) return;
		const at = Date.now() + COUNTDOWN * 1000;
		this.upNext = found;
		this.upNextIn = COUNTDOWN;
		this.#countdown = setInterval(() => {
			const slept = typeof this.sleep === 'number' && Date.now() >= this.sleep;
			if (slept || !preferences.series) return this.stay();
			const left = Math.ceil((at - Date.now()) / 1000);
			if (left > 0) this.upNextIn = left;
			else void this.playUpNext();
		}, 250);
	}

	/** Starts what was announced, or what has been put in the queue since. */
	async playUpNext() {
		const next = this.upNext;
		if (!next) return;
		this.stay();
		if (queue.items.length > 0) return this.playNext();
		const { sleep } = this;
		const opened = await this.open(next.work, next.edition);
		if (opened === 'opened') {
			this.sleep = typeof sleep === 'number' && sleep <= Date.now() ? null : sleep;
		}
	}

	/** Calls off what was about to start. */
	stay() {
		this.#continuing++;
		clearInterval(this.#countdown);
		this.upNext = null;
	}

	/** Adds the time since the last tick to the history, by the clock and not by the recording,
	 * so that speed and jumps make no difference. */
	#count() {
		const now = Date.now();
		// A long gap means the device slept, not that someone listened.
		const spent = this.#countedAt ? Math.min(now - this.#countedAt, 5000) : 0;
		this.#countedAt = now;
		const of = this.#current();
		if (!of || spent <= 0) return;
		const day = localDay(new Date(now));
		let stretch = this.#stretch;
		if (!stretch || stretch.day !== day || now - stretch.at > NEW_STRETCH_AFTER) {
			stretch = this.#stretch = {
				id: uuid(),
				of,
				day,
				start_ms: Math.round(this.position),
				position_ms: 0,
				listened_ms: 0,
				began_at: now - spent,
				layout: this.edition?.layout,
				at: now
			};
		}
		stretch.listened_ms += spent;
		stretch.position_ms = Math.round(this.position);
		stretch.at = now;
	}

	#save(finished?: boolean) {
		const current = this.#current();
		if (!current) return;
		this.#savedAt = Date.now();
		const place = this.#heardTo ?? this.position;
		if (this.episode) void outbox.played(current, place, this.#measured, finished);
		else void outbox.report(current, place, finished, this.edition?.layout);
		if (this.#stretch && this.#stretch.listened_ms >= 1000) {
			const { id, of, ...stretch } = this.#stretch;
			if (this.episode) void outbox.heardEpisode(id, { ...stretch, episode_id: of });
			else void outbox.heard(id, { ...stretch, edition_id: of });
		}
	}

	/** Moves on if this person listened further, or went back, somewhere else. */
	async #catchUp() {
		const id = this.#current();
		if (!id || (this.episode ? outbox.hasEpisode(id) : outbox.has(id))) return;
		const params = { path: { id } };
		let latest: Progress | null;
		try {
			latest = await ok(
				this.episode
					? api.GET('/api/v1/episodes/{id}/progress', { params })
					: api.GET('/api/v1/editions/{id}/progress', { params })
			);
		} catch {
			return; // Offline: carry on from here.
		}
		if (id === this.#current() && latest && latest.updated_at > this.#known) {
			// That position is in the book's present order, which may not be the one loaded here.
			if (await this.#reordered()) return;
			if (id !== this.#current()) return;
			this.#known = latest.updated_at;
			this.#heardTo = null;
			this.#go(latest.position_ms);
			this.#rewind(latest.updated_at);
			if (this.playing) this.#start();
		}
	}

	/** Reopens the book if its tracks have been reordered since it was opened here. */
	async #reordered(): Promise<boolean> {
		const { work, edition } = this;
		if (!work || !edition) return false;
		const fresh = await ok(
			api.GET('/api/v1/works/{id}', { params: { path: { id: work.id } } })
		).catch(() => null);
		const now = fresh?.editions.find((e) => e.id === edition.id);
		if (!now || now.layout === edition.layout || edition !== this.edition) return false;
		// Stopped without saving: this place must not replace the newer one.
		this.#audio.pause();
		this.playing = false;
		const rest = this.#rest;
		const listed = this.#listed;
		const sleep = this.sleep;
		if ((await this.open(work.id, edition.id)) === 'opened') {
			this.#rest = rest;
			this.#listed = listed;
			this.sleep = sleep;
		}
		return true;
	}

	/** Playback uses a cookie that may have expired. Renew it once, then say what is wrong. */
	async #recover() {
		const track = this.#tracks[this.#track];
		if (!track || !this.loaded) return;
		// Waiting below, the person may close the book, open another or jump elsewhere.
		const opening = this.#opening;
		const src = this.#audio.src;
		const moved = () =>
			opening !== this.#opening || src !== this.#audio.src || track !== this.#tracks[this.#track];
		const reload = () => {
			this.#load(track, (this.position - track.start) / 1000);
			if (this.playing) this.#start();
		};
		if (!this.#retried) {
			this.#retried = true;
			await session.refresh();
			if (!moved()) reload();
			return;
		}
		// A streaming node may be what failed. Podcast episodes never come from one.
		if (instance.streamingNodes && !this.episode && !this.#direct) {
			this.#direct = true;
			reload();
			return;
		}
		this.#retried = false;
		if (this.episode) {
			if (this.#converts(track)) return this.#giveUp(track);
			const why = await whyNotStreaming(track.id);
			if (moved()) return;
			// The episode is there, so it is the format: have the server convert the sound.
			// Video is left alone.
			if (why !== CANT_PLAY_EPISODE || track.format.startsWith('video/')) return this.#stop(why);
			try {
				const length = await measureForConverting(track.id);
				if (moved()) return;
				this.#measured = track.duration = length;
			} catch (error) {
				if (!moved()) this.#stop(`${CANT_PLAY_EPISODE} ${messageOf(error)}`);
				return;
			}
			this.#converting = true;
			this.loading = this.playing;
			reload();
			return;
		}
		try {
			await ok(
				api.GET('/api/v1/files/{id}/stream', {
					params: { path: { id: track.id }, query: this.#direct ? { direct: true } : {} },
					headers: { range: 'bytes=0-0' },
					parseAs: 'blob'
				})
			);
		} catch (error) {
			if (!moved()) this.#stop(messageOf(error));
			return;
		}
		if (moved()) return;
		if (this.#converts(track)) return this.#giveUp(track);
		// The file is there, so it is the format: have the server convert it.
		this.#converting = true;
		this.loading = this.playing;
		reload();
	}

	#giveUp(track: Track) {
		this.unplayable = track;
		this.#stop(
			`This browser can't play this ${track.format.toUpperCase()} file, and the server couldn't convert it just now.${
				track.convert ? ' Converting may be turned off on this server.' : ''
			}`
		);
	}

	#stop(why: string) {
		this.playing = false;
		this.loading = false;
		this.#countedAt = 0;
		this.error = why;
		this.#track = -1; // Pressing play loads the file again.
		this.#hold(false);
	}

	/**
	 * Keeps one of the account's places for what is in the player, or says it is paused. An
	 * account may be held to a number of things at once, and the server says when it is full.
	 */
	#hold(playing: boolean) {
		const id = this.#current();
		if (!id) return;
		if (playing) this.#heldAt = Date.now();
		// Looked up now: by the time this is sent, something else may be in the player.
		const kept = this.episode
			? keptEpisode(id).then(Boolean)
			: keptWork(this.work!.id, id, 'audiobook').then((k) => !!k?.ids.has(id));
		this.#told = this.#told.then(async () => {
			// A copy on this device is played without asking anyone.
			if (await kept) return;
			try {
				await ok(api.PUT('/api/v1/streams/{id}', { params: { path: { id } }, body: { playing } }));
			} catch (error) {
				// Anything else, such as no connection, is no reason to stop.
				const full = error instanceof ApiError && error.code === 'stream_limit';
				if (!full || id !== this.#current() || !this.playing) return;
				this.#save();
				this.#stop(error.message);
				this.#audio.pause();
			}
		});
	}

	/** Gives up the place held for what is in the player, when something else takes over. */
	#leave(next?: string) {
		const id = this.#current();
		if (id && id !== next) this.#told = this.#told.then(() => this.#release(id));
	}

	async #release(id: string) {
		try {
			await ok(api.DELETE('/api/v1/streams/{id}', { params: { path: { id } }, keepalive: true }));
		} catch {
			// Unheard of for long enough, the place is given away anyway.
		}
	}

	/** Takes the headset and lock screen buttons back, after something else had them. */
	takeMediaKeys() {
		if (!('mediaSession' in navigator)) return;
		navigator.mediaSession.metadata = null;
		this.#mediaKeys();
		if (this.loaded) this.#describe();
	}

	#mediaKeys() {
		if (!('mediaSession' in navigator)) return;
		const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
			['play', () => (this.upNext ? void this.playUpNext() : this.play())],
			['pause', () => (this.upNext ? this.stay() : this.pause())],
			['stop', () => this.close()],
			['seekbackward', (d) => this.skip(-(d.seekOffset ?? BACK / 1000) * 1000)],
			['seekforward', (d) => this.skip((d.seekOffset ?? FORWARD / 1000) * 1000)],
			['seekto', (d) => this.seek((d.seekTime ?? 0) * 1000)],
			['previoustrack', () => this.previousChapter()],
			['nexttrack', () => this.nextChapter()]
		];
		for (const [action, handler] of actions) {
			try {
				navigator.mediaSession.setActionHandler(action, handler);
			} catch {
				/* this browser does not know the action */
			}
		}
	}

	#describe() {
		if (!('mediaSession' in navigator)) return;
		if (this.episode) {
			const { episode, podcast_title: artist, cover } = this.episode;
			const src = `/api/v1/podcasts/${episode.podcast_id}/cover?size=large&v=${cover?.version}`;
			navigator.mediaSession.metadata = new MediaMetadata({
				title: episode.title,
				artist,
				artwork: cover ? [{ src, type: 'image/jpeg' }] : []
			});
			return;
		}
		if (!this.work) return;
		const { id, title, authors, cover } = this.work;
		const src = `/api/v1/works/${id}/cover?size=large&v=${cover?.version}`;
		navigator.mediaSession.metadata = new MediaMetadata({
			title,
			artist: names(authors),
			artwork: cover ? [{ src, type: 'image/jpeg' }] : []
		});
	}

	#tellPosition() {
		if (!('mediaSession' in navigator) || !this.duration) return;
		navigator.mediaSession.setPositionState?.({
			duration: this.duration / 1000,
			position: Math.min(this.position, this.duration) / 1000,
			playbackRate: this.rate
		});
	}
}

export const player = new Player();
