/** What a hosted server is allowed, beside how much of it is used. */
import type { components } from '#lib/api/schema.d.ts';
import { rate, size } from '#lib/dashboard.ts';

type Report = components['schemas']['PlanReport'];

export function planFacts({ limits, usage }: Report): [string, string][] {
	const of = (used: string, limit: number | null | undefined, shown: (limit: number) => string) =>
		limit == null ? `${used}, no limit` : `${used} of ${shown(limit)}`;
	const plain = (limit: number) => limit.toLocaleString();
	return [
		['Accounts', of(usage.users.toLocaleString(), limits.max_users, plain)],
		['Libraries', of(usage.libraries.toLocaleString(), limits.max_libraries, plain)],
		['Storage', of(size(usage.storage_bytes), limits.max_storage_bytes, size)],
		['Sent this month', of(size(usage.transfer_bytes), limits.monthly_transfer_bytes, size)],
		[
			'Transfer speed',
			limits.max_bytes_per_second == null
				? 'No limit'
				: `Up to ${rate(limits.max_bytes_per_second)}`
		],
		[
			'Conversions at once',
			limits.max_conversions == null ? 'No limit' : plain(limits.max_conversions)
		]
	];
}
