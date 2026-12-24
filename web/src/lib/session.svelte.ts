import type { components } from '#lib/api/schema.d.ts';
import * as store from '#lib/offline/store.ts';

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
	/** Signed in as last time, with no server to ask. Only what is kept here can be used. */
	offline = $state(false);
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

	async accept(response: SessionResponse) {
		// Before anything of this account is shown: whatever another one kept is removed.
		await store
			.claim(response.user)
			.then((emptied) => {
				if (emptied) this.#unmark();
				store.announce();
			})
			.catch(async () => {
				// The store could not be handed over, so nothing of another account may stay.
				const held = await store.owner().catch(() => undefined);
				if (held?.id !== response.user.id) await this.clearDevice();
			});
		this.offline = false;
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
		this.offline = false;
		// The sign-in is over, so what was kept under it goes too.
		void this.clearDevice();
	}

	/** Removes everything kept in the browser for use without a connection. */
	async clearDevice() {
		this.#unmark();
		await store
			.wipe()
			.then(store.announce)
			.catch(() => undefined);
	}

	/** Forgets how much was kept, so that emptying on purpose is not taken for loss. */
	#unmark() {
		for (const key of Object.keys(localStorage)) {
			if (key.startsWith('kept:')) localStorage.removeItem(key);
		}
	}

	/**
	 * Without a connection the server can't say who is signed in. Whoever last did, and has not
	 * signed out since, may use what they kept on this device.
	 */
	async resumeOffline(): Promise<boolean> {
		try {
			const owner = await store.owner();
			if (!owner || (await store.items(owner.id)).length === 0) return false;
			this.user = owner.user;
			this.offline = true;
			return true;
		} catch {
			return false;
		}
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
				await this.accept(await response.json());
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
