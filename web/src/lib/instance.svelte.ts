/**
 * What whoever hosts this server has set: its name and look, and whether it is suspended.
 * A server nobody hosts answers with none of it, and everything stays as it is.
 */
import { stylesheet } from '#lib/brand.ts';
import type { components } from '#lib/api/schema.d.ts';

type Told = components['schemas']['PublicInstance'];

const PRODUCT = 'Shelfphonic';

class Instance {
	#told = $state<Told>();
	#sheet: CSSStyleSheet | undefined;

	get name() {
		return this.#told?.name ?? PRODUCT;
	}
	get branded() {
		return Boolean(this.#told?.name || this.#told?.logo_version);
	}
	get logo() {
		const version = this.#told?.logo_version;
		return version ? `/api/v1/instance/logo?v=${version}` : '/icon.svg';
	}
	get supportUrl() {
		return this.#told?.support_url ?? undefined;
	}
	get suspended() {
		return this.#told?.suspended ?? false;
	}
	get suspensionMessage() {
		return this.#told?.suspension_message ?? undefined;
	}
	get transferExceeded() {
		return this.#told?.transfer_exceeded ?? false;
	}

	get streamingNodes() {
		return this.#told?.streaming_nodes ?? false;
	}

	/** Without a connection, or an answer, what was last heard stands. */
	async load(): Promise<void> {
		try {
			const response = await fetch('/api/v1/instance', { cache: 'no-store' });
			if (!response.ok) return;
			this.#told = (await response.json()) as Told;
		} catch {
			return;
		}
		this.#colour(this.#told.accent_color);
	}

	#colour(accent: string | null | undefined) {
		if (!accent && !this.#sheet) return;
		if (!this.#sheet) {
			this.#sheet = new CSSStyleSheet();
			document.adoptedStyleSheets = [...document.adoptedStyleSheets, this.#sheet];
		}
		this.#sheet.replaceSync(accent ? stylesheet(accent) : '');
	}
}

export const instance = new Instance();
