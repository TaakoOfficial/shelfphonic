import type { components } from '#lib/api/schema.d.ts';

export type Webhook = components['schemas']['Webhook'];
export type Event = components['schemas']['Event'];

export const events: { value: Event; label: string }[] = [
	{ value: 'books.added', label: 'Books added by a scan' },
	{ value: 'scan.finished', label: 'A scan finished or failed' },
	{ value: 'request.created', label: 'Someone asked for a book' },
	{ value: 'request.answered', label: 'A request was answered' },
	{ value: 'backup.failed', label: 'A scheduled backup failed' }
];

export const labelOf = (value: string) =>
	value === 'test' ? 'Test' : (events.find((event) => event.value === value)?.label ?? value);
