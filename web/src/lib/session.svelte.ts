import type { components } from '#lib/api/schema.d.ts';

type SessionResponse = components['schemas']['SessionResponse'];
type Me = components['schemas']['Me'];

const RENEW_EARLY_SECONDS = 60;

/**
 * The signed-in account. The access token stays in memory only; the refresh token is in a
 * cookie that scripts cannot read.
 */
class Session {
	user = $state<Me | null>(null);
	token = '';
	#expiresAt = 0;
	#timer: ReturnType<typeof setTimeout> | undefined;
	#started: Promise<void> | undefined;
	#refreshing: Promise<boolean> | undefined;

	/** Resumes the previous session, once. */
	start(): Promise<void> {
		this.#started ??= this.refresh().then(() => {
			// Timers sleep with the laptop; catch up when the page is looked at again.
			document.addEventListener('visibilitychange', () => {
				if (document.visibilityState === 'visible' && this.user && Date.now() > this.#expiresAt) {
					void this.refresh();
				}
			});
		});
		return this.#started;
	}

	accept(response: SessionResponse) {
		this.token = response.access_token;
		this.user = response.user;
		const seconds = Math.max(response.expires_in - RENEW_EARLY_SECONDS, 5);
		this.#expiresAt = Date.now() + seconds * 1000;
		clearTimeout(this.#timer);
		this.#timer = setTimeout(() => void this.refresh(), seconds * 1000);
	}

	forget() {
		clearTimeout(this.#timer);
		this.token = '';
		this.user = null;
	}

	/** Resolves to false if nobody is signed in any more. */
	refresh(): Promise<boolean> {
		this.#refreshing ??= this.#renew().finally(() => (this.#refreshing = undefined));
		return this.#refreshing;
	}

	async #renew(): Promise<boolean> {
		const request = () =>
			fetch('/api/v1/auth/refresh', {
				method: 'POST',
				headers: { 'content-type': 'application/json' },
				body: '{}'
			});
		try {
			// Tabs share one cookie, so only one may exchange it at a time. The lock is
			// missing on plain-HTTP addresses other than localhost.
			const response = navigator.locks
				? await navigator.locks.request('shelfphonic-refresh', request)
				: await request();
			if (response.ok) {
				this.accept(await response.json());
				return true;
			}
			if (response.status === 401) this.forget();
		} catch {
			// Offline. Keep the session; the next request will try again.
		}
		return false;
	}
}

export const session = new Session();
