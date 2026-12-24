/** How far to step back when listening resumes, by how long it had stopped. */
const STEPS: [atLeast: number, back: number][] = [
	[24 * 60 * 60_000, 30_000],
	[60 * 60_000, 20_000],
	[10 * 60_000, 10_000],
	[60_000, 5_000]
];

/** All in milliseconds. A pause under a minute, or a clock that went backwards, gives nothing. */
export function rewindFor(paused: number): number {
	return STEPS.find(([atLeast]) => paused >= atLeast)?.[1] ?? 0;
}
