/** How far someone has got with their goals, from nothing but what was recorded. */

type Day = { day: string; listened_ms: number };

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

/** Books finished for the first time in the year `today` is in, by this device's calendar. */
export function booksInYear(finishedAt: number[], today: string): number {
	const year = Number(today.slice(0, 4));
	return finishedAt.filter((at) => new Date(at).getFullYear() === year).length;
}

/** Whole minutes listened on a day. A minute not yet complete doesn't count. */
export function minutesOn(days: Day[], day: string): number {
	return Math.floor((days.find((d) => d.day === day)?.listened_ms ?? 0) / MINUTE);
}

/** Reading days in the shape the listening ones have, to be counted the same way. */
export function asListened(days: { day: string; read_ms: number }[]): Day[] {
	return days.map((d) => ({ day: d.day, listened_ms: d.read_ms }));
}

/** On how many of the last seven days, today included, that many minutes were listened. */
export function daysMet(days: Day[], today: string, minutes: number): number {
	const date = new Date(`${today}T00:00:00Z`);
	let met = 0;
	for (let i = 0; i < 7; i++) {
		if (minutesOn(days, date.toISOString().slice(0, 10)) >= minutes) met++;
		date.setUTCDate(date.getUTCDate() - 1);
	}
	return met;
}

/**
 * Days in a row with that many whole minutes of reading: the run up to today, which today not
 * having reached it yet doesn't end, and the longest there has been.
 */
export function readingStreaks(
	days: { day: string; read_ms: number }[],
	today: string,
	minutes: number
): { current: number; longest: number } {
	const met = new Set(
		days
			.filter((d) => Math.floor(d.read_ms / MINUTE) >= minutes)
			.map((d) => Date.parse(`${d.day}T00:00:00Z`) / DAY)
	);
	let longest = 0;
	for (const day of met) {
		if (met.has(day - 1)) continue;
		let length = 1;
		while (met.has(day + length)) length++;
		longest = Math.max(longest, length);
	}
	const now = Date.parse(`${today}T00:00:00Z`) / DAY;
	let day = met.has(now) ? now : now - 1;
	let current = 0;
	while (met.has(day--)) current++;
	return { current, longest };
}

/** A goal typed into a field: a whole number within bounds, nothing, or not one at all. */
export function goalOf(text: string, most: number): number | null | undefined {
	if (!text.trim()) return null;
	const value = Number(text);
	return Number.isInteger(value) && value >= 1 && value <= most ? value : undefined;
}
