/** How this device likes to show books. */

export type Theme = 'light' | 'sepia' | 'dark';

interface Settings {
	/** Percent. */
	size: number;
	/** Unset follows the app. */
	theme: Theme | null;
	double: boolean;
	fitWidth: boolean;
}

export const SIZES = { smallest: 80, largest: 220, step: 10 };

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
