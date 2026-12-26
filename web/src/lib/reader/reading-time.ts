/**
 * Records time spent reading a book here, while its tab is the one in front. See
 * docs/decisions/0036-reading-comfort-and-goals.md.
 */
import { localDay } from '#lib/format.ts';
import { outbox } from '#lib/outbox.ts';
import { uuid } from '#lib/player.svelte.ts';
import { ReadingClock } from './reading-clock.ts';

/** How often it looks whether the tab is still in front, and saves what was counted. */
const EVERY = 15_000;

/** Starts counting. Call `act` for every page turned, scroll, tap or key, and `end` to stop. */
export function trackReading(edition: string): { act: () => void; end: () => void } {
	/** One row on the server: a day's share of this visit to the book. */
	const begin = () => {
		const now = Date.now();
		return {
			id: uuid(),
			day: localDay(new Date(now)),
			began_at: now,
			clock: new ReadingClock(),
			sent: 0
		};
	};
	let stretch = begin();
	const inFront = () => document.visibilityState === 'visible' && document.hasFocus();

	function save() {
		const { id, day, began_at, clock, sent } = stretch;
		// A second or two is a book opened and shut.
		if (clock.read === sent || clock.read < 2000) return;
		stretch.sent = clock.read;
		void outbox.readFor(id, {
			edition_id: edition,
			day,
			read_ms: clock.read,
			began_at,
			at: Date.now()
		});
	}

	function act() {
		if (!inFront()) return stretch.clock.stop();
		if (localDay(new Date()) !== stretch.day) {
			save();
			stretch = begin();
		}
		stretch.clock.act(Date.now());
	}

	function look() {
		if (!inFront()) stretch.clock.stop();
		save();
	}

	const timer = setInterval(look, EVERY);
	document.addEventListener('visibilitychange', look);
	window.addEventListener('pagehide', save);
	// Opening the book is the first thing done with it.
	act();
	return {
		act,
		end() {
			clearInterval(timer);
			document.removeEventListener('visibilitychange', look);
			window.removeEventListener('pagehide', save);
			save();
		}
	};
}
