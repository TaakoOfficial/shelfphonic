/** How far someone has got with their goals, from nothing but what was recorded. */

type Day = { day: string; listened_ms: number };

const MINUTE = 60_000;

/** Books finished for the first time in the year `today` is in, by this device's calendar. */
export function booksInYear(finishedAt: number[], today: string): number {
	const year = Number(today.slice(0, 4));
	return finishedAt.filter((at) => new Date(at).getFullYear() === year).length;
}

/** Whole minutes listened on a day. A minute not yet complete doesn't count. */
export function minutesOn(days: Day[], day: string): number {
	return Math.floor((days.find((d) => d.day === day)?.listened_ms ?? 0) / MINUTE);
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

/** A goal typed into a field: a whole number within bounds, nothing, or not one at all. */
export function goalOf(text: string, most: number): number | null | undefined {
	if (!text.trim()) return null;
	const value = Number(text);
	return Number.isInteger(value) && value >= 1 && value <= most ? value : undefined;
}
