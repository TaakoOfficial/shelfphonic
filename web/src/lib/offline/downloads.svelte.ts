/**
 * Keeping books and episodes in the browser: one download at a time, which can be paused,
 * resumed and removed, and a check that the account may still have what is kept.
 */
import { api, ApiError, messageOf, ok, unreachable } from '#lib/api/client.ts';
import { outbox } from '#lib/outbox.ts';
import { session } from '#lib/session.svelte.ts';
import { fetchPart, Gone, REMOVED } from './fetch.ts';
import { prepare } from './plan.ts';
import * as store from './store.ts';
import { sync } from './sync.svelte.ts';
import type { Item, Removed } from './store.ts';

const NO_SPACE =
	'There is not enough space on this device. Remove something you have kept, or free up space, then resume.';
const LOST = 'The connection was lost. This carries on when it returns.';

const isFull = (error: unknown) =>
	error instanceof DOMException && error.name === 'QuotaExceededError';

/**
 * A dropped connection is a TypeError from `fetch`. A proxy answering for a server that is down
 * sends no code of ours; the server's own refusals do, and say more than "no connection".
 */
const isCutOff = (error: unknown) =>
	error instanceof TypeError ||
	(unreachable(error) && ['offline', 'short', 'unknown'].includes((error as ApiError).code));

export interface Wanted {
	kind: Item['kind'];
	/** The edition or episode. */
	id: string;
	/** The book or podcast. */
	page: string;
	title: string;
	by: string;
}

class Downloads {
	/** What this account keeps, newest first. */
	list = $state.raw<Item[]>([]);
	removed = $state.raw<Removed[]>([]);
	ready = $state(false);
	/** Why the store can't be used at all. */
	error = $state('');

	/** False on plain HTTP to another computer, where there is no service worker. */
	readonly supported = isSecureContext && 'serviceWorker' in navigator && 'indexedDB' in window;

	#queue: string[] = [];
	#current: { id: string; stop: AbortController } | null = null;
	#checking: Promise<void> | undefined;
	/** Why something stopped, when there was no room even to write that down. */
	#unsaved = new Map<string, Partial<Item>>();

	constructor() {
		if (!this.supported) return;
		store.listen(() => void this.load());
		addEventListener('online', () => void this.reconnected());
	}

	find(id: string): Item | undefined {
		return this.list.find((i) => i.id === id);
	}

	async load() {
		if (!this.supported || !session.user) {
			this.list = [];
			return;
		}
		try {
			const user = session.user.id;
			const [list, removed, locks] = await Promise.all([
				store.items(user),
				store.notices(),
				navigator.locks.query()
			]);
			const busy = new Set(locks.held?.map((l) => l.name));
			// Nothing where there was something, and nobody removed it: the browser did.
			const marker = `kept:${user}`;
			if (list.length === 0 && Number(localStorage.getItem(marker)) > 0) {
				const cleared = {
					title: 'Everything kept here',
					why: 'Your browser cleared it, usually to free space. Download it again when you like.'
				};
				removed.push(cleared);
				await store.addNotices(user, [cleared]);
			}
			localStorage.setItem(marker, String(list.length));
			this.list = list.map((item) => ({
				...item,
				// Left behind by a tab that was closed.
				...(item.state === 'downloading' &&
					!this.#queue.includes(item.id) &&
					this.#current?.id !== item.id &&
					!busy.has(`shelfphonic-kept:${item.id}`) && { state: 'paused' as const }),
				...this.#unsaved.get(item.id)
			}));
			this.removed = removed;
			this.error = '';
		} catch {
			this.error = 'This browser does not let pages keep files. A private window is one reason.';
		}
		// Removed elsewhere while it was being fetched.
		if (this.#current && !this.find(this.#current.id)) this.#current.stop.abort(REMOVED);
		this.ready = true;
	}

	#update(item: Item) {
		this.list = this.list.map((i) => (i.id === item.id ? item : i));
	}

	/** Remembers outside the store how much is in it, to notice if it is cleared. */
	#mark() {
		if (session.user) localStorage.setItem(`kept:${session.user.id}`, String(this.list.length));
	}

	async keep({ kind, id, page, title, by }: Wanted) {
		if (!session.user) return;
		// Asks the browser not to clear this away when it runs short. It may say no.
		void navigator.storage.persist?.().catch(() => false);
		const item: Item = {
			id,
			owner: session.user.id,
			kind,
			page,
			title,
			by,
			added: Date.now(),
			state: 'downloading',
			got: 0,
			size: null,
			done: 0,
			parts: 0
		};
		try {
			if (!(await store.add(item))) return;
		} catch (error) {
			this.error = isFull(error) ? NO_SPACE : messageOf(error);
			return;
		}
		this.list = [item, ...this.list.filter((i) => i.id !== id)];
		this.#mark();
		this.#enqueue(id);
	}

	/** Changes what is shown, and writes it down if there is room. */
	async #set(id: string, edit: (item: Item) => void) {
		try {
			const changed = await store.change(id, edit);
			this.#unsaved.delete(id);
			if (changed) this.#update(changed);
			return Boolean(changed);
		} catch {
			const shown = this.find(id);
			if (!shown) return false;
			const copy = { ...shown };
			edit(copy);
			const { state, error, waiting } = copy;
			this.#unsaved.set(id, { state, error, waiting });
			this.#update(copy);
			return true;
		}
	}

	async resume(id: string) {
		const running = this.#current?.id === id && !this.#current.stop.signal.aborted;
		if (running || this.#queue.includes(id)) return;
		const there = await this.#set(id, (item) => {
			item.state = 'downloading';
			delete item.error;
			delete item.waiting;
		});
		if (!there) return this.load();
		this.#enqueue(id);
	}

	async pause(id: string) {
		this.#queue = this.#queue.filter((q) => q !== id);
		if (this.#current?.id === id) this.#current.stop.abort();
		await this.#set(id, (item) => {
			item.state = 'paused';
			delete item.waiting;
		});
		store.announce();
	}

	async remove(id: string) {
		this.#queue = this.#queue.filter((q) => q !== id);
		if (this.#current?.id === id) this.#current.stop.abort(REMOVED);
		this.#unsaved.delete(id);
		this.list = this.list.filter((i) => i.id !== id);
		// Before the removal, which other tabs hear of.
		this.#mark();
		await store.remove(id);
		store.announce();
	}

	async removeAll() {
		for (const { id } of [...this.list]) await this.remove(id);
	}

	async dismiss() {
		await store.setNotices([]);
		this.removed = [];
	}

	#enqueue(id: string) {
		if (!this.#queue.includes(id)) this.#queue.push(id);
		void this.#pump();
	}

	async #pump() {
		if (this.#current) return;
		const id = this.#queue.shift();
		if (!id) return;
		const stop = new AbortController();
		this.#current = { id, stop };
		try {
			// Only one tab may fetch an item.
			await navigator.locks.request(
				`shelfphonic-kept:${id}`,
				{ ifAvailable: true },
				async (lock) => lock && this.#run(id, stop.signal)
			);
		} finally {
			this.#current = null;
			void this.#pump();
		}
	}

	async #run(id: string, signal: AbortSignal) {
		const progress = (item: Item) => {
			// Paused or removed: what arrives late must not bring it back.
			if (!signal.aborted) this.#update(item);
		};
		try {
			const item = await store.item(id);
			if (!item || this.find(id)?.state !== 'downloading') return;
			await prepare(item, signal, progress);
			store.announce();
			const planned = await store.item(id);
			if (!planned) return;
			if (planned.size !== null) {
				const { quota, usage } = await navigator.storage.estimate();
				if (quota !== undefined && quota - (usage ?? 0) < planned.size - planned.got) {
					throw new DOMException('no room', 'QuotaExceededError');
				}
			}
			for (const part of await store.parts(id)) {
				signal.throwIfAborted();
				if (!part.done) await fetchPart(part, signal, progress);
			}
			const finished = await store.change(id, (held) => {
				held.state = 'done';
				held.size = held.got;
			});
			if (finished) this.#update(finished);
		} catch (error) {
			if (signal.aborted || error instanceof Gone) return;
			await this.#failed(id, error);
		} finally {
			store.announce();
		}
	}

	async #failed(id: string, error: unknown) {
		const full = isFull(error);
		const waiting = !full && isCutOff(error);
		await this.#set(id, (item) => {
			item.state = waiting ? 'paused' : 'failed';
			item.waiting = waiting;
			item.error = full ? NO_SPACE : waiting ? LOST : messageOf(error);
		});
	}

	/** Carries on what stopped for want of a connection, and looks at what may be kept. */
	async reconnected() {
		if (session.offline) await session.refresh();
		// Shows what is kept in any case; the rest needs the server.
		await this.check();
		if (session.offline) return;
		for (const item of this.list) {
			if (item.state === 'paused' && item.waiting) await this.resume(item.id);
		}
	}

	/**
	 * Removes what this account may no longer have: the permission to download, or the library,
	 * may have been taken away. Also takes up what the server now says about the rest.
	 */
	check(): Promise<void> {
		this.#checking ??= this.#check().finally(() => (this.#checking = undefined));
		return this.#checking;
	}

	async #check() {
		await this.load();
		const user = session.user;
		if (!user || session.offline || this.list.length === 0) return;
		// What was heard without a connection goes first, so that the server's answer has it.
		await outbox.flush();
		await sync.flush();
		const removed: Removed[] = [];
		const take = async (item: Item, why: string) => {
			removed.push({ title: item.title, why });
			await this.remove(item.id);
		};
		// Another tab may sign a different account in while this waits on the server, and its
		// answers say nothing about these copies.
		const changed = () => session.user?.id !== user.id;
		for (const item of this.list) {
			if (changed()) return;
			// The permission as of the last time the server was asked, minutes ago at most.
			if (!session.user?.can_download) {
				await take(item, 'Your account may no longer download files.');
				continue;
			}
			try {
				const params = { path: { id: item.page } };
				if (item.kind === 'episode') {
					const episode = await ok(
						api.GET('/api/v1/episodes/{id}', { params: { path: { id: item.id } } })
					);
					// What is still to be sent is newer than what the server says.
					if (!outbox.pending(item.id)) {
						await store.change(item.id, (held) => void (held.episode = episode));
					}
				} else {
					const work = await ok(api.GET('/api/v1/works/{id}', { params }));
					if (!work.editions.some((e) => e.id === item.id)) {
						await take(item, 'It is no longer part of that book.');
					} else if (!outbox.pending(item.id)) {
						await store.change(item.id, (held) => void (held.work = work));
					}
					if (item.kind === 'audiobook') {
						const bookmarks = await ok(
							api.GET('/api/v1/editions/{id}/bookmarks', { params: { path: { id: item.id } } })
						);
						await store.change(item.id, (held) => void (held.bookmarks = bookmarks));
					} else if (item.kind === 'ebook') {
						// What was marked on another device, to be used here without a connection.
						const annotations = await ok(
							api.GET('/api/v1/editions/{id}/annotations', { params: { path: { id: item.id } } })
						);
						await store.change(item.id, (held) => void (held.annotations = annotations));
					}
				}
			} catch (error) {
				if (changed()) return;
				if (error instanceof ApiError && [403, 404].includes(error.status)) {
					await take(item, 'It was moved or removed, or your account can no longer see it.');
				} else if (unreachable(error)) break;
			}
		}
		if (removed.length > 0) {
			await store.addNotices(user.id, removed);
		}
		await this.load();
	}
}

export const downloads = new Downloads();
