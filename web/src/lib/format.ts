export function duration(ms: number): string {
	const minutes = Math.round(ms / 60_000);
	if (minutes < 1) return 'under a minute';
	const hours = Math.floor(minutes / 60);
	const rest = minutes % 60;
	if (hours === 0) return `${rest} min`;
	return rest === 0 ? `${hours} hr` : `${hours} hr ${rest} min`;
}

/** Position in a recording: 1:02:03 or 2:03. */
export function timestamp(ms: number): string {
	const total = Math.floor(ms / 1000);
	const pad = (n: number) => String(n).padStart(2, '0');
	const hours = Math.floor(total / 3600);
	const minutes = Math.floor((total % 3600) / 60);
	return hours > 0
		? `${hours}:${pad(minutes)}:${pad(total % 60)}`
		: `${minutes}:${pad(total % 60)}`;
}

/** How far along, from 0 to 1. A started book always shows a little. */
export function fraction(progress: {
	position_ms: number;
	finished: boolean;
	duration_ms?: number | null;
	/** Set for a book that is read. */
	fraction?: number | null;
}): number {
	if (progress.finished) return 1;
	if (progress.fraction != null) return Math.min(Math.max(progress.fraction, 0.02), 1);
	if (!progress.duration_ms) return 0.02;
	return Math.min(Math.max(progress.position_ms / progress.duration_ms, 0.02), 1);
}

export function bytes(size: number): string {
	const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
	let unit = 0;
	while (size >= 1000 && unit < units.length - 1) {
		size /= 1000;
		unit++;
	}
	return `${unit === 0 || size >= 100 ? Math.round(size) : size.toFixed(1)} ${units[unit]}`;
}

export function when(ms: number): string {
	return new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** `YYYY-MM-DD` as the calendar here has it. */
/** Every age a book can be rated for. */
export const AGES = Array.from({ length: 19 }, (_, age) => age);

export function ageLabel(age: number): string {
	return age === 0 ? 'All ages' : `${age} and over`;
}

export function localDay(date: Date): string {
	const pad = (n: number) => String(n).padStart(2, '0');
	return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

export function count(n: number, one: string, many = `${one}s`): string {
	return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

export function names(people: { name: string }[]): string {
	return people.map((p) => p.name).join(', ');
}

/** A readable name for a session's user agent. */
export function device(agent: string): string {
	const browser = /Edg\//.test(agent)
		? 'Edge'
		: /Firefox\//.test(agent)
			? 'Firefox'
			: /Chrome\//.test(agent)
				? 'Chrome'
				: /Safari\//.test(agent)
					? 'Safari'
					: null;
	const system = /iPhone|iPad/.test(agent)
		? 'iOS'
		: /Android/.test(agent)
			? 'Android'
			: /Windows/.test(agent)
				? 'Windows'
				: /Mac OS X/.test(agent)
					? 'macOS'
					: /Linux/.test(agent)
						? 'Linux'
						: null;
	return browser && system ? `${browser} on ${system}` : agent;
}

/** Reads names typed as "Ann Lee; Bob Ray". */
export function splitNames(text: string): string[] {
	return text
		.split(/[;\n]/)
		.map((n) => n.trim())
		.filter(Boolean);
}

/** The same book always gets the same binding. */
export function clothColour(seed: string): string {
	let hash = 0;
	for (const char of seed) hash = (hash * 31 + char.charCodeAt(0)) | 0;
	const cloths = ['#47406f', '#2f5560', '#6a3f52', '#3f5a45', '#6b4f36', '#3a4a72'];
	return cloths[Math.abs(hash) % cloths.length] ?? '#47406f';
}
