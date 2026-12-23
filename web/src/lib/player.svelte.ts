import {
	api,
	messageOf,
	ok,
	type Chapter,
	type Edition,
	type ListDetail,
	type Progress,
	type WorkDetail
} from '#lib/api/client.ts';
import { localDay, names } from '#lib/format.ts';
import { outbox, type Stretch } from '#lib/outbox.ts';
import { session } from '#lib/session.svelte.ts';

const SAVE_EVERY = 10_000;
/** A break this long ends one entry in the listening history and begins another. */
const NEW_STRETCH_AFTER = 10 * 60_000;
/** After a pause this long, another device may have moved on. */
const RECHECK_AFTER = 60_000;
export const BACK = 15_000;
export const FORWARD = 30_000;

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
}

/** The files that can be played, and where each begins in the whole recording. */
export function tracksOf(files: Edition['files']): Track[] {
	let start = 0;
	return files.flatMap(({ id, name, format, duration_ms: duration }) => {
		if (!duration) return [];
		start += duration;
		return [{ id, name, format, start: start - duration, duration }];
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

/** The one thing playing in this tab. All times are milliseconds in the whole recording. */
class Player {
	work = $state.raw<WorkDetail | null>(null);
	edition = $state.raw<Edition | null>(null);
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

	#audio = new Audio();
	#tracks: Track[] = [];
	#track = -1;
	/** Where to go once the browser knows the file, in seconds. */
	#pending: number | null = null;
	#savedAt = 0;
	#pausedAt = 0;
	#known = 0;
	#retried = false;
	/** True once this browser has failed to play the files as they are. */
	#converting = false;
	/** Where in the track a converted stream begins, in milliseconds. */
	#from = 0;
	#opening = 0;
	/** The entry in the listening history that playing now adds to. */
	#stretch: (Stretch & { id: string }) | null = null;
	/** When time spent listening was last counted. 0 while nothing is heard. */
	#countedAt = 0;
	/** What plays after this book. */
	#queue: Queued[] = [];

	duration = $derived(this.edition?.duration_ms ?? 0);
	chapters = $derived<Chapter[]>(this.edition?.chapters ?? []);
	chapterIndex = $derived(
		indexAt(
			this.chapters.map((c) => c.start_ms),
			this.position
		)
	);
	chapter = $derived(this.chapters[this.chapterIndex]);

	constructor() {
		const audio = this.#audio;
		audio.preload = 'auto';
		audio.volume = this.volume;
		audio.defaultPlaybackRate = this.rate;
		audio.addEventListener('loadedmetadata', () => {
			if (this.#pending !== null) audio.currentTime = this.#pending;
			this.#pending = null;
		});
		audio.addEventListener('timeupdate', () => this.#tick());
		audio.addEventListener('waiting', () => {
			this.loading = true;
			this.#countedAt = 0;
		});
		audio.addEventListener('playing', () => {
			this.loading = false;
			this.#retried = false;
			this.#countedAt = Date.now();
		});
		audio.addEventListener('ended', () => this.#next());
		// Also when a headset or another app pauses it.
		audio.addEventListener('pause', () => {
			if (!audio.ended && this.playing) this.pause();
		});
		audio.addEventListener('error', () => void this.#recover());

		outbox.onSaved = (id, progress) => {
			if (id === this.edition?.id) this.#known = progress.updated_at;
		};
		addEventListener('online', () => void outbox.flush());
		addEventListener('pagehide', () => this.playing && this.#save());
		document.addEventListener('visibilitychange', () => {
			if (document.visibilityState === 'hidden' && this.playing) this.#save();
		});
		this.#mediaKeys();
	}

	/**
	 * Starts a book where the person left it, or at a given position. With a queue, the books
	 * after it play when it ends.
	 */
	async open(workId: string, editionId?: string, at?: number, queue: Queued[] = []) {
		if (this.edition && this.playing) this.pause();
		const turn = ++this.#opening;
		this.#queue = queue;
		this.error = '';
		this.unplayable = null;
		this.loading = true;
		try {
			await outbox.flush();
			const work = await ok(api.GET('/api/v1/works/{id}', { params: { path: { id: workId } } }));
			if (turn !== this.#opening) return;
			const wanted = editionId ?? work.progress?.edition_id;
			const playable = work.editions.filter(
				(e) => e.kind === 'audiobook' && e.status === 'present' && tracksOf(e.files).length > 0
			);
			const edition = playable.find((e) => e.id === wanted) ?? playable[0];
			if (!edition) throw new Error('This book has no audio that can be played.');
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
			this.#describe();
			this.#go(at ?? (progress && !progress.finished ? progress.position_ms : 0));
			this.play();
		} catch (error) {
			if (turn !== this.#opening) return;
			this.loading = false;
			this.error = messageOf(error);
		}
	}

	play() {
		if (!this.edition) return;
		this.error = '';
		this.unplayable = null;
		const ended = this.position >= this.duration;
		if (ended || this.#track < 0) this.#go(ended ? 0 : this.position);
		if (this.#pausedAt && Date.now() - this.#pausedAt > RECHECK_AFTER) void this.#catchUp();
		this.playing = true;
		this.#start();
	}

	pause() {
		this.playing = false;
		this.loading = false;
		this.#countedAt = 0;
		this.#pausedAt = Date.now();
		if (typeof this.sleep === 'number') this.sleep = null;
		this.#audio.pause();
		this.#save();
	}

	toggle() {
		if (this.playing) this.pause();
		else this.play();
	}

	seek(position: number) {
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
		this.#audio.defaultPlaybackRate = this.#audio.playbackRate = rate;
		localStorage.setItem('rate', String(rate));
		this.#tellPosition();
	}

	setVolume(volume: number) {
		this.volume = this.#audio.volume = volume;
		localStorage.setItem('volume', String(volume));
	}

	/** Puts the player away. */
	close() {
		if (this.playing) this.pause();
		this.#opening++;
		this.#audio.removeAttribute('src');
		this.#audio.load();
		this.#queue = [];
		this.work = this.edition = this.unplayable = null;
		this.#stretch = null;
		this.#track = -1;
		this.error = '';
		if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
	}

	#go(position: number) {
		const target = Math.min(Math.max(position, 0), this.duration);
		const index = indexAt(
			this.#tracks.map((t) => t.start),
			target
		);
		const track = this.#tracks[index];
		if (!track) return;
		// There is nothing to convert at the very end, so a jump there plays the last second.
		const last = this.#converting ? Math.max(track.duration - 1000, 0) : track.duration;
		const offset = Math.min(target - track.start, last) / 1000;
		// A converted stream can't be sought in: a new one is asked for from there.
		if (index !== this.#track || this.#converting) {
			this.#track = index;
			this.#load(track, offset);
		} else if (this.#audio.readyState === 0) this.#pending = offset;
		else this.#audio.currentTime = offset;
		this.position = target;
		this.#tellPosition();
	}

	#load(track: Track, offset: number) {
		this.#countedAt = 0;
		if (this.#converting) {
			this.#from = Math.round(offset * 1000);
			this.#pending = null;
			this.#audio.src = `/api/v1/files/${track.id}/converted?start_ms=${this.#from}`;
		} else {
			this.#from = 0;
			this.#pending = offset;
			this.#audio.src = `/api/v1/files/${track.id}/stream`;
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
				? this.chapterIndex === chapter + 1
				: this.sleep !== null && Date.now() >= this.sleep;
		if (slept) {
			this.sleep = null;
			this.pause();
		} else if (Date.now() - this.#savedAt > SAVE_EVERY) {
			this.#save();
			this.#tellPosition();
		}
	}

	#next() {
		// A converted stream also ends when the server gives up on it: after a long pause, or
		// when converting fails. That must never count as having heard the rest.
		const track = this.#tracks[this.#track];
		const short = track && this.position < track.start + track.duration - 5000;
		if (this.#converting && short) {
			// Carry on from here, unless this attempt got nowhere.
			if (this.#audio.currentTime > 1) {
				this.#go(this.position);
				this.#start();
			} else this.#giveUp(track);
			return;
		}
		const next = this.#tracks[this.#track + 1];
		if (next) {
			const stop = this.sleep === 'chapter' && this.chapters.some((c) => c.start_ms === next.start);
			this.#go(next.start);
			if (stop) {
				this.sleep = null;
				this.pause();
			} else this.#start();
			return;
		}
		this.playing = false;
		this.position = this.duration;
		this.#save(true);
		void this.#nextBook();
	}

	async #nextBook() {
		const at = this.#queue.findIndex((q) => q.edition === this.edition?.id);
		const next = at < 0 ? undefined : this.#queue[at + 1];
		const sleep = this.sleep;
		if (sleep === 'chapter') this.sleep = null;
		if (!next || sleep === 'chapter' || (sleep !== null && Date.now() >= sleep)) return;
		await this.open(next.work, next.edition, undefined, this.#queue);
		// A timer set for the night carries on into the next book.
		this.sleep = sleep;
	}

	/** Adds the time since the last tick to the history, by the clock and not by the recording,
	 * so that speed and jumps make no difference. */
	#count() {
		const now = Date.now();
		// A long gap means the device slept, not that someone listened.
		const spent = this.#countedAt ? Math.min(now - this.#countedAt, 5000) : 0;
		this.#countedAt = now;
		const edition = this.edition?.id;
		if (!edition || spent <= 0) return;
		const day = localDay(new Date(now));
		let stretch = this.#stretch;
		if (!stretch || stretch.day !== day || now - stretch.at > NEW_STRETCH_AFTER) {
			stretch = this.#stretch = {
				id: uuid(),
				edition_id: edition,
				day,
				start_ms: Math.round(this.position),
				position_ms: 0,
				listened_ms: 0,
				began_at: now - spent,
				at: now
			};
		}
		stretch.listened_ms += spent;
		stretch.position_ms = Math.round(this.position);
		stretch.at = now;
	}

	#save(finished?: boolean) {
		if (!this.edition) return;
		this.#savedAt = Date.now();
		void outbox.report(this.edition.id, this.position, finished);
		if (this.#stretch && this.#stretch.listened_ms >= 1000) {
			const { id, ...stretch } = this.#stretch;
			void outbox.heard(id, stretch);
		}
	}

	/** Moves on if this person listened further, or went back, somewhere else. */
	async #catchUp() {
		const id = this.edition?.id;
		if (!id || outbox.has(id)) return;
		let latest: Progress | null;
		try {
			latest = await ok(api.GET('/api/v1/editions/{id}/progress', { params: { path: { id } } }));
		} catch {
			return; // Offline: carry on from here.
		}
		if (id === this.edition?.id && latest && latest.updated_at > this.#known) {
			this.#known = latest.updated_at;
			this.#go(latest.position_ms);
			if (this.playing) this.#start();
		}
	}

	/** Playback uses a cookie that may have expired. Renew it once, then say what is wrong. */
	async #recover() {
		const track = this.#tracks[this.#track];
		if (!track || !this.edition) return;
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
		this.#retried = false;
		try {
			await ok(
				api.GET('/api/v1/files/{id}/stream', {
					params: { path: { id: track.id } },
					headers: { range: 'bytes=0-0' },
					parseAs: 'blob'
				})
			);
		} catch (error) {
			if (!moved()) this.#stop(messageOf(error));
			return;
		}
		if (moved()) return;
		if (this.#converting) return this.#giveUp(track);
		// The file is there, so it is the format: have the server convert it.
		this.#converting = true;
		this.loading = this.playing;
		reload();
	}

	#giveUp(track: Track) {
		this.unplayable = track;
		this.#stop(
			`This browser can't play this ${track.format.toUpperCase()} file, and the server couldn't convert it just now.`
		);
	}

	#stop(why: string) {
		this.playing = false;
		this.loading = false;
		this.#countedAt = 0;
		this.error = why;
		this.#track = -1; // Pressing play loads the file again.
	}

	#mediaKeys() {
		if (!('mediaSession' in navigator)) return;
		const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
			['play', () => this.play()],
			['pause', () => this.pause()],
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
		if (!('mediaSession' in navigator) || !this.work) return;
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
