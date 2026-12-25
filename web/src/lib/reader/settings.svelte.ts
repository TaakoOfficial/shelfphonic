/** How this device likes to show books. */

export type Theme = 'light' | 'sepia' | 'dark';
export type Flow = 'paged' | 'scroll';
export type Margins = 'narrow' | 'medium' | 'wide';
export type Spacing = 'tight' | 'normal' | 'relaxed' | 'loose';

interface Settings {
	/** Percent. */
	size: number;
	/** Unset follows the app. */
	theme: Theme | null;
	double: boolean;
	fitWidth: boolean;
	flow: Flow;
	margins: Margins;
	spacing: Spacing;
	/** One of `FAMILIES`, or `own:` and the id of an uploaded font. */
	font: string;
}

export const SIZES = { smallest: 80, largest: 220, step: 10 };

export const SPACINGS: Record<Spacing, { label: string; height: number }> = {
	tight: { label: 'Tight', height: 1.3 },
	normal: { label: 'Normal', height: 1.55 },
	relaxed: { label: 'Relaxed', height: 1.8 },
	loose: { label: 'Loose', height: 2.1 }
};

export const MARGINS: Record<Margins, string> = {
	narrow: 'Narrow',
	medium: 'Medium',
	wide: 'Wide'
};

/** Fonts every device has something for. */
export const FAMILIES: Record<string, { label: string; stack: string }> = {
	serif: { label: 'Serif', stack: "Georgia, 'Times New Roman', serif" },
	sans: { label: 'Sans-serif', stack: 'system-ui, -apple-system, Roboto, Arial, sans-serif' },
	mono: { label: 'Monospace', stack: 'ui-monospace, Menlo, Consolas, monospace' }
};

const OWN = 'own:';
export const ownChoice = (id: string) => `${OWN}${id}`;

/**
 * The CSS families for a choice, and the uploaded font to load for it if there is one. A
 * choice that means nothing gets the serif.
 */
export function familyOf(choice: string): { stack: string; own: string | null } {
	const id = choice.startsWith(OWN) ? choice.slice(OWN.length) : '';
	// The id becomes part of a CSS value, so nothing but what ids are made of.
	if (/^[0-9a-f-]{1,64}$/i.test(id)) {
		return { stack: `'own-${id}', ${FAMILIES.serif!.stack}`, own: id };
	}
	const known = Object.hasOwn(FAMILIES, choice) ? FAMILIES[choice] : FAMILIES.serif;
	return { stack: known!.stack, own: null };
}

function saved(): Partial<Settings> {
	try {
		return JSON.parse(localStorage.getItem('reader') ?? '{}') as Partial<Settings>;
	} catch {
		return {};
	}
}

class ReaderSettings {
	#values = $state<Settings>({
		size: 110,
		theme: null,
		double: false,
		fitWidth: false,
		flow: 'paged',
		margins: 'medium',
		spacing: 'normal',
		font: 'serif',
		...saved()
	});

	get size() {
		return Math.min(Math.max(Number(this.#values.size) || 110, SIZES.smallest), SIZES.largest);
	}
	get theme(): Theme {
		return this.#values.theme ?? (document.documentElement.dataset.theme as Theme) ?? 'dark';
	}
	get double() {
		return this.#values.double;
	}
	get fitWidth() {
		return this.#values.fitWidth;
	}
	get flow(): Flow {
		return this.#values.flow === 'scroll' ? 'scroll' : 'paged';
	}
	get margins(): Margins {
		return Object.hasOwn(MARGINS, this.#values.margins) ? this.#values.margins : 'medium';
	}
	get spacing(): Spacing {
		return Object.hasOwn(SPACINGS, this.#values.spacing) ? this.#values.spacing : 'normal';
	}
	get font() {
		return String(this.#values.font);
	}

	set<K extends keyof Settings>(name: K, value: Settings[K]) {
		this.#values[name] = value;
		try {
			localStorage.setItem('reader', JSON.stringify(this.#values));
		} catch {
			/* storage is blocked or full; the choice lasts until the page closes */
		}
	}
}

export const settings = new ReaderSettings();
