/**
 * Plays a book's own narration and keeps the text with it. It is given what it needs, the
 * page and the sound, so that it can be tried without a browser.
 * See docs/decisions/0048-read-along.md.
 */
import type { BookClip } from '#lib/api/client.ts';
import type { Span } from './anchor.ts';
import { anchorsOf, firstFrom, runsOn } from './narration.ts';
import type { Place } from './position.ts';

/** How often the server is told that this is playing, and the place is saved. */
const HOLD_EVERY = 30_000;
const SAVE_EVERY = 10_000;

/** The page the text is shown on. */
export interface Stage {
	/** The chapter on screen. */
	readonly chapter: number;
	/** The character of it that the screen begins with. */
	readonly offset: number;
	/** Resolves once what was last asked for is on screen. */
	settled(): Promise<unknown>;
	/** Says which elements of a chapter can be tapped to play from. */
	offer(chapter: number, anchors: string[]): void;
	/** Shows a chapter, if it isn't, without saving a place. False if it can't be shown. */
	show(chapter: number): Promise<boolean>;
	/** Where the elements of a shown chapter begin and end in its text. */
	spans(chapter: number, anchors: string[]): Map<string, Span>;
	/**
	 * Highlights what is being read, and brings it into view if asked to. Gives the place it
	 * is at and whether the page moved, or null if the element isn't there.
	 */
	speak(
		chapter: number,
		anchor: string | null,
		follow: boolean
	): { place: Place; turned: boolean } | null;
	/** Takes all of the above away. */
	hush(): void;
}

/** What is used of an audio element. */
export interface Sound {
	src: string;
	currentTime: number;
	playbackRate: number;
	defaultPlaybackRate: number;
	readonly readyState: number;
	readonly paused: boolean;
	readonly ended: boolean;
	readonly seeking: boolean;
	play(): Promise<void>;
	pause(): void;
	load(): void;
	removeAttribute(name: string): void;
	addEventListener(name: string, listener: () => void): void;
}

export interface Setting {
	chapters: { narrated?: boolean }[];
	clips(chapter: number): Promise<BookClip[]>;
	/** Where a recording is loaded from. */
	address(audio: string): string;
	stage(): Stage | null;
	save(place: Place): void;
	/** True while playing, false when paused, null when done. */
	hold(playing: boolean | null): Promise<void>;
	/** Signs in again if need be, then says why a recording can't be had. */
	explain(audio: string): Promise<string>;
	rate(): number;
	sound: Sound;
}

export class Narrator {
	playing = $state(false);
	error = $state('');
	/** Something to say that is not an error. */
	note = $state('');
	/** The chapter being read aloud, and its clips. */
	chapter = $state(0);
	clips = $state.raw<BookClip[]>([]);
	index = $state(0);
	/** Whether the page goes with the voice. */
	following = $state(true);

	#setting: Setting;
	// Nothing on screen follows this.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	#cache = new Map<number, Promise<BookClip[]>>();
	/** Raised whenever what was asked for changes, to drop what was on its way. */
	#turn = 0;
	/** There is a clip to carry on from. */
	#cued = false;
	/** The person went elsewhere, so play starts from what they see. */
	#moved = false;
	/** A chapter is being fetched; the clock of the old one means nothing. */
	#changing = false;
	#source = '';
	#pending: number | null = null;
	#retried = false;
	#place: Place | null = null;
	#savedAt = 0;
	#heldAt = 0;
	#closed = false;

	constructor(setting: Setting) {
		this.#setting = setting;
		const { sound } = setting;
		sound.addEventListener('loadedmetadata', () => {
			if (this.#pending !== null) sound.currentTime = this.#pending;
			this.#pending = null;
		});
		sound.addEventListener('timeupdate', () => this.tick());
		sound.addEventListener('playing', () => (this.#retried = false));
		sound.addEventListener('ended', () => {
			if (this.playing && !this.#changing && sound.ended) void this.#step(1, true);
		});
		// Also when a headset or another app pauses it.
		sound.addEventListener('pause', () => {
			if (this.playing && sound.paused && !sound.ended && !this.#changing) this.pause();
		});
		sound.addEventListener('error', () => void this.#recover());
	}

	#narrated(chapter: number): boolean {
		return !!this.#setting.chapters[chapter]?.narrated;
	}

	#clipsOf(chapter: number): Promise<BookClip[]> {
		let found = this.#cache.get(chapter);
		if (!found) {
			found = this.#setting.clips(chapter);
			this.#cache.set(chapter, found);
			// It can be asked for again.
			found.catch(() => this.#cache.delete(chapter));
		}
		return found;
	}

	/** Makes the chapter on screen ready to be tapped. Call when another one is shown. */
	async offer() {
		const stage = this.#setting.stage();
		if (!stage) return;
		const { chapter } = stage;
		if (!this.#narrated(chapter)) {
			this.note = this.playing ? '' : 'This section has no narration. Play skips to the next.';
			return;
		}
		try {
			const clips = await this.#clipsOf(chapter);
			if (this.#closed) return;
			this.note = '';
			stage.offer(chapter, anchorsOf(clips));
			// What the controls act on follows the page until something is being heard.
			if (!this.playing && (!this.#cued || this.#moved)) {
				this.#cued = false;
				this.chapter = chapter;
				this.clips = clips;
				this.index = Math.max(
					firstFrom(clips, stage.spans(chapter, anchorsOf(clips)), stage.offset),
					0
				);
			}
		} catch {
			this.error = "The narration couldn't be loaded. Check your connection.";
		}
	}

	async play() {
		if (this.playing || this.#closed) return;
		this.error = '';
		this.note = '';
		if (!this.#cued || this.#moved) {
			if (!(await this.#cueFromPage())) return;
		} else if (this.following) void this.#present();
		this.playing = true;
		this.#start();
	}

	pause() {
		if (!this.playing) return;
		this.playing = false;
		this.#setting.sound.pause();
		this.#save();
		// Someone who paused while looking elsewhere means what they are looking at.
		if (!this.following) this.#moved = true;
		void this.#setting.hold(false);
	}

	toggle() {
		if (this.playing) this.pause();
		else void this.play();
	}

	/** To a sentence of this chapter, counted from 0. */
	seek(index: number) {
		if (!this.clips.length) return;
		this.following = true;
		this.#cue(this.chapter, this.clips, Math.min(Math.max(index, 0), this.clips.length - 1));
		if (this.playing) this.#start();
	}

	next() {
		void this.#step(1, false);
	}

	previous() {
		void this.#step(-1, false);
	}

	/** Plays from the element the person pressed. */
	async playFrom(chapter: number, anchor: string) {
		const turn = ++this.#turn;
		const clips = await this.#clipsOf(chapter).catch(() => null);
		if (turn !== this.#turn || this.#closed) return;
		const index = clips?.findIndex((clip) => clip.anchor === anchor) ?? -1;
		if (!clips || index < 0) return;
		this.error = '';
		this.following = true;
		this.#cue(chapter, clips, index);
		this.playing = true;
		this.#start();
	}

	/** The person went somewhere else in the book. */
	wandered() {
		this.#turn++;
		this.#changing = false;
		if (this.playing) this.following = false;
		else this.#moved = true;
	}

	/** Back to where the voice is. */
	back() {
		this.following = true;
		this.#moved = false;
		void this.#present();
	}

	/** A change of speed. */
	paced() {
		const rate = this.#setting.rate();
		this.#setting.sound.playbackRate = this.#setting.sound.defaultPlaybackRate = rate;
	}

	/** Moves on once the recording has passed the end of the clip. Call often while playing. */
	tick() {
		if (!this.playing || this.#changing || this.#pending !== null) return;
		const { sound } = this.#setting;
		if (Date.now() - this.#heldAt > HOLD_EVERY) this.#hold();
		const end = this.clips[this.index]?.end_ms;
		if (!sound.seeking && end != null && sound.currentTime * 1000 >= end - 5) {
			void this.#step(1, true);
		}
	}

	close() {
		this.pause();
		this.#save();
		this.#closed = true;
		this.#turn++;
		const { sound } = this.#setting;
		sound.removeAttribute('src');
		sound.load();
		this.#setting.stage()?.hush();
		void this.#setting.hold(null);
	}

	/** Starts from what is on screen, or the next chapter that has narration. */
	async #cueFromPage(): Promise<boolean> {
		const stage = this.#setting.stage();
		if (!stage) return false;
		// Arriving somewhere counts as the person having moved, so the turn is taken only once the
		// page is there. Otherwise play pressed while it loads would be dropped.
		let arriving;
		do {
			arriving = stage.settled();
			await arriving;
		} while (arriving !== stage.settled());
		if (this.playing || this.#closed) return false;
		// Something else chose where to play from in the meantime.
		if (this.#cued && !this.#moved) return true;
		const turn = ++this.#turn;
		const { chapter: from, offset } = stage;
		for (let chapter = from; chapter < this.#setting.chapters.length; chapter++) {
			if (!this.#narrated(chapter)) continue;
			let clips: BookClip[];
			try {
				clips = await this.#clipsOf(chapter);
			} catch {
				this.error = "The narration couldn't be loaded. Check your connection.";
				return false;
			}
			if (turn !== this.#turn) return false;
			let index = 0;
			if (chapter === from) {
				const anchors = anchorsOf(clips);
				stage.offer(chapter, anchors);
				index = firstFrom(clips, stage.spans(chapter, anchors), offset);
			}
			if (index < 0 || !clips.length) continue;
			this.following = true;
			this.#cue(chapter, clips, index);
			return true;
		}
		this.note = 'There is no narration from here on.';
		return false;
	}

	#cue(chapter: number, clips: BookClip[], index: number) {
		this.chapter = chapter;
		this.clips = clips;
		this.index = index;
		this.#cued = true;
		this.#moved = false;
		this.#changing = false;
		this.#load(clips[index]!);
		void this.#present();
	}

	#load(clip: BookClip) {
		const { sound } = this.#setting;
		const source = this.#setting.address(clip.audio);
		if (source !== this.#source) {
			this.#source = source;
			sound.src = source;
			this.paced();
		}
		const at = clip.start_ms / 1000;
		if (sound.readyState === 0) this.#pending = at;
		else {
			this.#pending = null;
			sound.currentTime = at;
		}
	}

	#start() {
		const { sound } = this.#setting;
		this.paced();
		this.#hold();
		sound.play().catch((error: unknown) => {
			// Some browsers want a second press, because fetching took a moment.
			if (error instanceof DOMException && error.name === 'NotAllowedError') {
				this.playing = false;
				this.note = 'Press play to start.';
			}
		});
	}

	#hold() {
		this.#heldAt = Date.now();
		this.#setting.hold(true).catch((error: unknown) => {
			// The account plays as many things as it may.
			this.#stop(error instanceof Error ? error.message : 'Playing was stopped.');
		});
	}

	#stop(why: string) {
		this.pause();
		this.error = why;
	}

	/** One sentence on or back, into the neighbouring chapter if this one is at its end. */
	async #step(by: 1 | -1, heard: boolean) {
		const clip = this.clips[this.index];
		const next = this.clips[this.index + by];
		if (next && clip) {
			this.index += by;
			if (!heard) this.following = true;
			// Chosen, so it is what play carries on from.
			this.#cued = true;
			this.#moved = false;
			// A recording that has run out can't go on, whatever the times say.
			if (!(heard && runsOn(clip, next) && !this.#setting.sound.ended)) {
				this.#load(next);
				if (this.playing) this.#start();
			}
			await this.#present();
			return;
		}
		const turn = ++this.#turn;
		this.#changing = true;
		if (heard) this.#setting.sound.pause();
		for (let at = this.chapter + by; at >= 0 && at < this.#setting.chapters.length; at += by) {
			if (!this.#narrated(at)) continue;
			const clips = await this.#clipsOf(at).catch(() => null);
			if (turn !== this.#turn) return;
			if (!clips) {
				this.#changing = false;
				this.#stop("The narration couldn't be loaded. Check your connection.");
				return;
			}
			if (!clips.length) continue;
			if (!heard) this.following = true;
			this.#cue(at, clips, by > 0 ? 0 : clips.length - 1);
			if (this.playing) this.#start();
			return;
		}
		this.#changing = false;
		if (heard) {
			this.pause();
			this.#cued = false;
			this.note = 'End of the narration.';
		}
	}

	/** Puts the text where the voice is. */
	async #present() {
		const stage = this.#setting.stage();
		if (!stage) return;
		const { chapter } = this;
		const anchors = anchorsOf(this.clips);
		if (this.following && !(await stage.show(chapter))) {
			this.#stop("This part of the book couldn't be shown.");
			return;
		}
		// The voice, or the person, may have moved on while the chapter was fetched.
		if (this.#closed || chapter !== this.chapter) return;
		stage.offer(chapter, anchors);
		const anchor = this.clips[this.index]?.anchor ?? null;
		const shown = stage.speak(chapter, anchor, this.following);
		if (!shown || !this.following) return;
		this.#place = shown.place;
		if (shown.turned || Date.now() - this.#savedAt > SAVE_EVERY) this.#save();
	}

	#save() {
		if (!this.#place) return;
		this.#savedAt = Date.now();
		if (this.following) this.#setting.save(this.#place);
	}

	/** A recording failed: the sign-in may have run out. Try once more, then say what is wrong. */
	async #recover() {
		const clip = this.clips[this.index];
		if (!clip || this.#closed) return;
		const turn = this.#turn;
		const source = this.#source;
		const why = await this.#setting.explain(clip.audio);
		if (turn !== this.#turn || source !== this.#source || this.#closed) return;
		if (!this.#retried) {
			this.#retried = true;
			this.#source = '';
			this.#load(clip);
			if (this.playing) this.#start();
			return;
		}
		this.#source = '';
		this.#cued = false;
		this.#stop(why);
	}
}
