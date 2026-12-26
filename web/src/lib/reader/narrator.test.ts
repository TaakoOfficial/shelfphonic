import { describe, expect, test, vi } from 'vitest';
import type { BookClip } from '#lib/api/client.ts';
import { anchorsOf, firstFrom, runsOn } from './narration.ts';
import { Narrator, type Setting, type Sound, type Stage } from './narrator.svelte.ts';

const clip = (anchor: string | null, start_ms: number, end_ms: number | null, audio = 'a.mp3') =>
	({ anchor, audio, start_ms, end_ms }) satisfies BookClip;

describe('the order of clips', () => {
	test('plays on only where the recording goes straight on', () => {
		expect(runsOn(clip('a', 0, 1000), clip('b', 1000, 2000))).toBe(true);
		expect(runsOn(clip('a', 0, 1000), clip('b', 1050, 2000))).toBe(true);
		expect(runsOn(clip('a', 0, 1000), clip('b', 1500, 2000))).toBe(false);
		expect(runsOn(clip('a', 0, 1000), clip('b', 0, 2000))).toBe(false);
		expect(runsOn(clip('a', 0, null), clip('b', 1000, 2000))).toBe(false);
		expect(runsOn(clip('a', 0, 1000), clip('b', 1000, 2000, 'b.mp3'))).toBe(false);
	});

	test('starts at the first clip reading from a place on', () => {
		const clips = [clip('one', 0, 1), clip('gone', 1, 2), clip('two', 2, 3)];
		const spans = new Map([
			['one', { start: 0, end: 10 }],
			['two', { start: 10, end: 25 }]
		]);
		expect(firstFrom(clips, spans, 0)).toBe(0);
		expect(firstFrom(clips, spans, 9)).toBe(0);
		expect(firstFrom(clips, spans, 10)).toBe(2);
		expect(firstFrom(clips, spans, 25)).toBe(-1);
		expect(firstFrom([clip(null, 0, 1)], spans, 99)).toBe(0);
		expect(anchorsOf([...clips, clip('one', 3, 4), clip(null, 4, 5)])).toEqual([
			'one',
			'gone',
			'two'
		]);
	});
});

class FakeSound implements Sound {
	src = '';
	currentTime = 0;
	playbackRate = 1;
	defaultPlaybackRate = 1;
	readyState = 1;
	paused = true;
	ended = false;
	seeking = false;
	#heard: Record<string, (() => void)[]> = {};
	addEventListener(name: string, listener: () => void) {
		(this.#heard[name] ??= []).push(listener);
	}
	emit(name: string) {
		for (const listener of this.#heard[name] ?? []) listener();
	}
	play() {
		this.paused = false;
		this.ended = false;
		return Promise.resolve();
	}
	pause() {
		this.paused = true;
	}
	load() {}
	removeAttribute() {
		this.src = '';
	}
}

const BOOK: Record<number, BookClip[]> = {
	0: [clip('a', 0, 1000), clip('b', 1000, 2000), clip('c', 5000, null)],
	2: [clip('d', 0, 1000, 'b.mp3')]
};
const SPANS: Record<string, { start: number; end: number }> = {
	a: { start: 0, end: 10 },
	b: { start: 10, end: 20 },
	c: { start: 20, end: 30 },
	d: { start: 0, end: 10 }
};

function setup() {
	const sound = new FakeSound();
	const page = {
		chapter: 0,
		offset: 0,
		spoken: null as string | null,
		offered: new Set<number>(),
		arriving: Promise.resolve()
	};
	const stage: Stage = {
		get chapter() {
			return page.chapter;
		},
		get offset() {
			return page.offset;
		},
		settled: () => page.arriving,
		offer: (chapter) => void page.offered.add(chapter),
		show: (chapter) => {
			page.chapter = chapter;
			return Promise.resolve(true);
		},
		spans: (_, anchors) => new Map(anchors.map((a) => [a, SPANS[a]!])),
		speak: (chapter, anchor) => {
			page.spoken = anchor;
			return {
				place: { location: `${chapter}:${SPANS[anchor!]!.start}`, fraction: 0.5 },
				turned: false
			};
		},
		hush: () => (page.spoken = null)
	};
	const save = vi.fn();
	const hold = vi.fn<Setting['hold']>(() => Promise.resolve());
	const explain = vi.fn(() => Promise.resolve('The recording is damaged.'));
	const narrator = new Narrator({
		chapters: [{ narrated: true }, { narrated: false }, { narrated: true }],
		clips: (chapter) => Promise.resolve(BOOK[chapter] ?? []),
		address: (audio) => `/audio/${audio}`,
		stage: () => stage,
		save,
		hold,
		explain,
		rate: () => 1.5,
		sound
	});
	/** Lets the recording reach a time, and whatever follows from that happen. */
	async function reach(seconds: number) {
		sound.currentTime = seconds;
		narrator.tick();
		await new Promise((done) => setTimeout(done));
	}
	return { narrator, sound, page, save, hold, explain, reach };
}

describe('reading along', () => {
	test('plays clip after clip, moving the recording only where it must', async () => {
		const { narrator, sound, page, reach, hold } = setup();
		await narrator.play();
		expect([sound.src, sound.currentTime, sound.paused]).toEqual(['/audio/a.mp3', 0, false]);
		expect(sound.playbackRate).toBe(1.5);
		expect(page.spoken).toBe('a');
		expect(hold).toHaveBeenCalledWith(true);

		await reach(1.02);
		// The same recording goes straight on.
		expect([narrator.index, sound.currentTime, page.spoken]).toEqual([1, 1.02, 'b']);
		await reach(2.01);
		// Here it does not: the next clip begins later.
		expect([narrator.index, sound.currentTime, page.spoken]).toEqual([2, 5, 'c']);
	});

	test('goes on to the next narrated chapter, and stops after the last', async () => {
		const { narrator, sound, page, save } = setup();
		await narrator.play();
		narrator.seek(2);
		sound.ended = true;
		sound.emit('ended');
		await new Promise((done) => setTimeout(done));
		expect([narrator.chapter, page.chapter, sound.src, page.spoken]).toEqual([
			2,
			2,
			'/audio/b.mp3',
			'd'
		]);
		expect(narrator.playing).toBe(true);
		sound.ended = true;
		sound.emit('ended');
		await new Promise((done) => setTimeout(done));
		expect([narrator.playing, narrator.note]).toEqual([false, 'End of the narration.']);
		expect(save).toHaveBeenLastCalledWith({ location: '2:0', fraction: 0.5 });
	});

	test('starts from the page that is shown, and remembers where it was', async () => {
		const { narrator, page, reach, save } = setup();
		page.offset = 12;
		await narrator.play();
		expect([narrator.index, page.spoken]).toEqual([1, 'b']);
		narrator.pause();
		expect(save).toHaveBeenLastCalledWith({ location: '0:10', fraction: 0.5 });
		// Pressing play again carries on from the same clip.
		await reach(0);
		await narrator.play();
		expect(narrator.index).toBe(1);
		// Unless the person has gone elsewhere in the meantime.
		narrator.pause();
		page.offset = 20;
		narrator.wandered();
		await narrator.play();
		expect(narrator.index).toBe(2);
	});

	test('leaves the page alone once the person looks elsewhere, until asked back', async () => {
		const { narrator, page, reach, save } = setup();
		await narrator.play();
		save.mockClear();
		narrator.wandered();
		page.chapter = 2;
		await reach(1.01);
		expect([narrator.following, page.chapter, narrator.index]).toEqual([false, 2, 1]);
		expect(save).not.toHaveBeenCalled();
		narrator.back();
		await new Promise((done) => setTimeout(done));
		expect([narrator.following, page.chapter, page.spoken]).toEqual([true, 0, 'b']);
	});

	test('steps and jumps by sentence, across chapters', async () => {
		const { narrator, sound } = setup();
		await narrator.playFrom(0, 'c');
		expect([narrator.playing, narrator.index, sound.currentTime]).toEqual([true, 2, 5]);
		narrator.next();
		await new Promise((done) => setTimeout(done));
		expect([narrator.chapter, narrator.index]).toEqual([2, 0]);
		narrator.previous();
		await new Promise((done) => setTimeout(done));
		expect([narrator.chapter, narrator.index]).toEqual([0, 2]);
		narrator.seek(99);
		expect(narrator.index).toBe(2);
		await narrator.playFrom(0, 'nothing');
		expect(narrator.index).toBe(2);
	});

	test('keeps a sentence chosen before play', async () => {
		const { narrator, page } = setup();
		await narrator.offer();
		narrator.next();
		await new Promise((done) => setTimeout(done));
		expect([narrator.playing, page.spoken]).toEqual([false, 'b']);
		await narrator.play();
		expect(narrator.index).toBe(1);
	});

	test('follows the page with its controls while paused elsewhere', async () => {
		const { narrator, page } = setup();
		await narrator.play();
		narrator.pause();
		narrator.wandered();
		page.chapter = 2;
		await narrator.offer();
		expect([narrator.chapter, narrator.clips.length, narrator.index]).toEqual([2, 1, 0]);
	});

	test('is not dropped by the page arriving while play waits for it', async () => {
		const { narrator, page } = setup();
		let arrive = () => {};
		page.arriving = new Promise<void>((done) => (arrive = done));
		const playing = narrator.play();
		// The page reports the move as it lands, before anything waiting on it goes on.
		page.chapter = 2;
		narrator.wandered();
		arrive();
		await playing;
		expect(narrator.playing).toBe(true);
		expect(page.spoken).toBe('d');
	});

	test('waits for a page on its way before starting from it', async () => {
		const { narrator, page } = setup();
		let arrive = () => {};
		page.arriving = new Promise((done) => (arrive = done));
		const playing = narrator.play();
		page.chapter = 2;
		arrive();
		await playing;
		expect([narrator.chapter, page.spoken]).toEqual([2, 'd']);
	});

	test('moves on when a recording is shorter than its overlay says', async () => {
		const { narrator, sound } = setup();
		await narrator.play();
		sound.ended = true;
		sound.paused = true;
		sound.emit('ended');
		await new Promise((done) => setTimeout(done));
		// The next clip would run on, but there is nothing to run on in: it is loaded and played.
		expect([narrator.index, sound.currentTime, sound.paused]).toEqual([1, 1, false]);
	});

	test('tries a failed recording once more, then says why', async () => {
		const { narrator, sound, explain } = setup();
		await narrator.play();
		sound.emit('error');
		await new Promise((done) => setTimeout(done));
		expect([narrator.playing, narrator.error, sound.src]).toEqual([true, '', '/audio/a.mp3']);
		sound.emit('error');
		await new Promise((done) => setTimeout(done));
		expect([narrator.playing, narrator.error]).toEqual([false, 'The recording is damaged.']);
		expect(explain).toHaveBeenCalledTimes(2);
	});

	test('stops when the account may play no more, and lets go on closing', async () => {
		const { narrator, sound, hold, page } = setup();
		hold.mockRejectedValueOnce(new Error('This account can play one thing at once.'));
		await narrator.play();
		await new Promise((done) => setTimeout(done));
		expect([narrator.playing, sound.paused]).toEqual([false, true]);
		expect(narrator.error).toBe('This account can play one thing at once.');
		await narrator.play();
		narrator.close();
		expect([sound.src, page.spoken]).toEqual(['', null]);
		expect(hold).toHaveBeenLastCalledWith(null);
	});

	test('a pause from outside, as from a headset, pauses it', async () => {
		const { narrator, sound } = setup();
		await narrator.play();
		sound.paused = true;
		sound.emit('pause');
		expect(narrator.playing).toBe(false);
	});
});
