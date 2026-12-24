import { api, ok } from '#lib/api/client.ts';

/** What the requests button has to say. */
class Requests {
	/** Requests waiting for an answer, which only administrators are told. */
	waiting = $state(0);
	/** Answers to your own requests that you haven't been shown. */
	unread = $state(0);
	#asked = 0;

	async refresh(admin: boolean) {
		const asked = ++this.#asked;
		try {
			const [waiting, unread] = await Promise.all([
				admin ? ok(api.GET('/api/v1/requests/waiting')).then((r) => r.open) : 0,
				ok(api.GET('/api/v1/requests/unread')).then((r) => r.unread)
			]);
			// An answer that comes back late must not replace a newer one.
			if (asked === this.#asked) Object.assign(this, { waiting, unread });
		} catch {
			// A number that can't be fetched is left as it was; the page itself reports problems.
		}
	}

	async seen(ids: string[], admin: boolean) {
		try {
			await ok(api.POST('/api/v1/requests/seen', { body: { ids } }));
		} catch {
			// They stay news, and are sent again the next time they are shown.
		}
		await this.refresh(admin);
	}
}

export const requests = new Requests();
