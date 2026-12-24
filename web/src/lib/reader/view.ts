/** What the three kinds of viewer share with the page around them. */
import type { Place } from './position.ts';

export interface Heading {
	title: string;
	depth: number;
	go: () => void;
}

export interface Status {
	/** Where the reader is, in words. */
	label: string;
	/** For the slider along the bottom. */
	value: number;
	min: number;
	max: number;
	contents: Heading[];
}

export interface ViewProps {
	edition: string;
	/** The saved place to open at. */
	start: string | undefined;
	status: Status;
	/** The reader moved; save where they are. */
	onmove: (place: Place) => void;
	onkey: (event: KeyboardEvent) => void;
	/** The person tapped or swiped towards a side. */
	onturn: (side: 'left' | 'right') => void;
}

export const EMPTY: Status = { label: '', value: 0, min: 0, max: 0, contents: [] };
