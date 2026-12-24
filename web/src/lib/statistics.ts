/** Grouping recorded days into the periods a chart shows. Days are `YYYY-MM-DD`. */

export type Unit = 'day' | 'week' | 'month';

export interface Period {
	/** The first day of the period. */
	start: string;
	ms: number;
}

const SHOWN: Record<Unit, number> = { day: 14, week: 12, month: 12 };

// Calendar days have no time zone, so the arithmetic is done in UTC.
const parse = (day: string) => new Date(`${day}T00:00:00Z`);
const format = (date: Date) => date.toISOString().slice(0, 10);

/** The first day of the period holding `day`. Weeks start on Monday. */
export function startOf(day: string, unit: Unit): string {
	const date = parse(day);
	if (unit === 'week') date.setUTCDate(date.getUTCDate() - ((date.getUTCDay() + 6) % 7));
	if (unit === 'month') date.setUTCDate(1);
	return format(date);
}

function before(start: string, unit: Unit): string {
	const date = parse(start);
	if (unit === 'month') date.setUTCMonth(date.getUTCMonth() - 1);
	else date.setUTCDate(date.getUTCDate() - (unit === 'week' ? 7 : 1));
	return format(date);
}

/** The latest periods up to the one holding `today`, oldest first, quiet ones included. */
export function periods(
	days: { day: string; listened_ms: number }[],
	today: string,
	unit: Unit
): Period[] {
	const out: Period[] = [];
	let start = startOf(today, unit);
	for (let i = 0; i < SHOWN[unit]; i++) {
		out.unshift({ start, ms: 0 });
		start = before(start, unit);
	}
	const byStart = new Map(out.map((p) => [p.start, p]));
	for (const { day, listened_ms } of days) {
		const period = byStart.get(startOf(day, unit));
		if (period) period.ms += listened_ms;
	}
	return out;
}

export function label(start: string, unit: Unit, long = false): string {
	const options: Intl.DateTimeFormatOptions =
		unit === 'month'
			? { month: long ? 'long' : 'short', year: long ? 'numeric' : undefined }
			: { day: 'numeric', month: 'short' };
	const text = parse(start).toLocaleDateString(undefined, { ...options, timeZone: 'UTC' });
	return long && unit === 'week' ? `Week of ${text}` : text;
}
