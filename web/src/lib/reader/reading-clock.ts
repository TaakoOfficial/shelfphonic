/**
 * Counts reading from what the person does, not from a page being open: the time between two
 * actions counts if they are close together. Time after the last action never does, so a book
 * left open adds nothing.
 */

/** The longest two actions can be apart and still be one stretch of reading. */
export const IDLE_MS = 3 * 60_000;

export class ReadingClock {
	/** What has been counted. */
	read = 0;
	#last: number | null = null;

	/** The person turned a page, scrolled, tapped or pressed something, at `now`. */
	act(now: number) {
		const since = this.#last === null ? -1 : now - this.#last;
		// A clock set back gives a negative time, which is not reading either.
		if (since >= 0 && since <= IDLE_MS) this.read += since;
		this.#last = now;
	}

	/** They looked away: whatever comes next starts afresh. */
	stop() {
		this.#last = null;
	}
}
