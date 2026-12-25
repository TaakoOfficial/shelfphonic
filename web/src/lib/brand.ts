/** A host's colour, moved just far enough to be readable in either theme. */

/** The panel each theme draws on; see app.css. */
export const PANELS = { dark: '#141926', light: '#f8f9fc' } as const;

type Colour = [number, number, number];

const parse = (hex: string): Colour =>
	[1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16)) as Colour;

const format = (colour: Colour) =>
	'#' + colour.map((channel) => Math.round(channel).toString(16).padStart(2, '0')).join('');

function luminance(colour: Colour): number {
	const linear = (channel: number) => {
		const c = channel / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	};
	const [r, g, b] = colour;
	return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

export function contrast(a: string, b: string): number {
	const first = luminance(parse(a));
	const second = luminance(parse(b));
	return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
}

/**
 * The colour itself if text in it can be read on the background, and otherwise as little
 * lighter or darker as makes it so.
 */
export function readable(colour: string, background: string): string {
	const toward = luminance(parse(background)) < 0.2 ? 255 : 0;
	const start = parse(colour);
	for (let step = 0; step <= 20; step++) {
		const mixed = format(start.map((c) => c + ((toward - c) * step) / 20) as Colour);
		if (contrast(mixed, background) >= 4.5) return mixed;
	}
	return format([toward, toward, toward]);
}

/** Black or white, whichever reads better on the colour. */
export const on = (colour: string) =>
	contrast(colour, '#000000') >= contrast(colour, '#ffffff') ? '#000000' : '#ffffff';

export function stylesheet(accent: string): string {
	const rule = (selector: string, background: string) => {
		const colour = readable(accent, background);
		return `${selector} { --accent: ${colour}; --on-accent: ${on(colour)}; }`;
	};
	return [rule(':root', PANELS.dark), rule(":root[data-theme='light']", PANELS.light)].join('\n');
}
