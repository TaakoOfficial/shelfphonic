/** The sections of the home page, and the words for what is suggested on it. */
import type { components } from '#lib/api/schema.d.ts';

export type Section = components['schemas']['Section'];
export type SectionId = components['schemas']['SectionId'];
type Reason = components['schemas']['Reason'];

export const sectionNames: Record<SectionId, string> = {
	continue: 'Continue',
	collection: 'Your collection',
	also_started: 'Also started',
	next_in_series: 'Next in your series',
	recommended: 'Recommended for you',
	new_episodes: 'New podcast episodes',
	recently_added: 'Recently added',
	favourites: 'Favourite authors and narrators',
	lists: 'Your lists',
	shelves: 'Shelves by library or format'
};

export function because({ kind, name, title }: Reason): string {
	switch (kind) {
		case 'series':
			return `In the ${name} series, like ${title}`;
		case 'author':
			return `By ${name}, who also wrote ${title}`;
		case 'narrator':
			return `Read by ${name}, who also read ${title}`;
		case 'genre':
			return `${name}, like ${title}`;
	}
}

/** The sections with one moved a place up (-1) or down (1). At an end they stay as they are. */
export function moved(sections: Section[], index: number, by: -1 | 1): Section[] {
	const other = index + by;
	if (index < 0 || index >= sections.length || other < 0 || other >= sections.length)
		return sections;
	const next = [...sections];
	[next[index], next[other]] = [next[other]!, next[index]!];
	return next;
}
