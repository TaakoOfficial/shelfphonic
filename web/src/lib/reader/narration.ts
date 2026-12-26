/**
 * The order in which a media overlay is played. The times are the book's own: nothing here
 * works out when a sentence is said.
 */
import type { BookClip } from '#lib/api/client.ts';
import type { Span } from './anchor.ts';

/** Clips that follow this closely in one recording are played straight through. */
const SEAMLESS_MS = 100;

/** Whether the next clip is simply what the recording goes on to, so that it need not move. */
export function runsOn(clip: BookClip, next: BookClip): boolean {
	return (
		clip.audio === next.audio &&
		clip.end_ms != null &&
		Math.abs(next.start_ms - clip.end_ms) <= SEAMLESS_MS
	);
}

/**
 * The first clip that reads something at or after this character of the chapter. A clip for
 * the whole chapter always does; one whose element is not there never does. -1 if none.
 */
export function firstFrom(clips: BookClip[], spans: Map<string, Span>, offset: number): number {
	return clips.findIndex((clip) => {
		if (clip.anchor == null) return true;
		const span = spans.get(clip.anchor);
		return !!span && (span.end > offset || span.start >= offset);
	});
}

/** The elements of a chapter that have narration. */
export function anchorsOf(clips: BookClip[]): string[] {
	return [...new Set(clips.flatMap((clip) => (clip.anchor ? [clip.anchor] : [])))];
}
