import { api, ok } from '#lib/api/client.ts';

/** How many book requests are waiting, which only administrators are told. */
class Requests {
	waiting = $state(0);

	async refresh() {
		try {
			this.waiting = (await ok(api.GET('/api/v1/requests/waiting'))).open;
		} catch {
			// A number that can't be fetched is left as it was; the page itself reports problems.
		}
	}
}

export const requests = new Requests();
