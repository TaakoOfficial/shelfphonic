import { messageOf } from '#lib/api/client.ts';

/** Tracks one action a person started: whether it is running and how it went. */
export class Task {
	busy = $state(false);
	error = $state('');
	done = $state('');

	/** Returns true if the work succeeded. Ignores a second start while running. */
	async run(work: () => Promise<unknown>, done = ''): Promise<boolean> {
		if (this.busy) return false;
		this.busy = true;
		this.error = '';
		this.done = '';
		try {
			await work();
			this.done = done;
			return true;
		} catch (error) {
			this.error = messageOf(error);
			return false;
		} finally {
			this.busy = false;
		}
	}
}
