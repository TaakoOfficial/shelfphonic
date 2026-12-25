/** A place in a recording as a person edits it: `1:02:03.5`, `2:03` or `7`. */
export function editableTime(ms: number): string {
	const total = Math.max(0, Math.round(ms));
	const hours = Math.floor(total / 3_600_000);
	const minutes = Math.floor(total / 60_000) % 60;
	const seconds = Math.floor(total / 1000) % 60;
	const rest = total % 1000;
	const two = (n: number) => String(n).padStart(2, '0');
	const fraction = rest ? `.${String(rest).padStart(3, '0').replace(/0+$/, '')}` : '';
	const clock = hours ? `${hours}:${two(minutes)}` : String(minutes);
	return `${clock}:${two(seconds)}${fraction}`;
}

/** What `editableTime` writes, or plain seconds. Undefined when it is neither. */
export function parseTime(text: string): number | undefined {
	const parts = text.trim().split(':');
	const seconds = parts.pop() ?? '';
	if (parts.length > 2 || !/^\d+(\.\d{1,3})?$/.test(seconds)) return undefined;
	if (!parts.every((part) => /^\d+$/.test(part))) return undefined;
	const whole = Number(seconds);
	if (parts.length > 0 && whole >= 60) return undefined;
	const minutes = parts.reduce((total, part) => total * 60 + Number(part), 0);
	return Math.round((minutes * 60 + whole) * 1000);
}

export interface Draft {
	title: string;
	start: string;
	/** Empty means: up to the next chapter. */
	end: string;
}

interface Mark {
	title: string;
	start_ms: number;
	end_ms: number;
}

/** Saved chapters as fields to edit. An end is shown only where it leaves a hole or overlaps. */
export function drafts(chapters: Mark[], duration: number): Draft[] {
	return chapters.map((chapter, i) => {
		const next = chapters[i + 1]?.start_ms ?? duration;
		return {
			title: chapter.title,
			start: editableTime(chapter.start_ms),
			end: chapter.end_ms === next ? '' : editableTime(chapter.end_ms)
		};
	});
}

/** The fields as they are sent, or what is wrong with the first that can't be read. */
export function toChapters(
	list: Draft[]
): { chapters: { title: string; start_ms: number; end_ms?: number }[] } | { error: string } {
	const chapters = [];
	for (const [i, draft] of list.entries()) {
		const start_ms = parseTime(draft.start);
		const end_ms = draft.end.trim() ? parseTime(draft.end) : undefined;
		if (!draft.title.trim()) return { error: `Chapter ${i + 1} needs a name.` };
		if (start_ms === undefined || (draft.end.trim() && end_ms === undefined)) {
			return { error: `Chapter ${i + 1} has a time that can't be read. Write it like 1:02:03.` };
		}
		chapters.push({ title: draft.title, start_ms, end_ms });
	}
	return { chapters };
}

/** The list with one entry moved up or down. */
export function moved<T>(list: T[], from: number, by: -1 | 1): T[] {
	const to = from + by;
	if (to < 0 || to >= list.length) return list;
	const copy = [...list];
	copy.splice(to, 0, ...copy.splice(from, 1));
	return copy;
}
