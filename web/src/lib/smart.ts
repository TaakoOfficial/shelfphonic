/** The words for smart collection rules, shared by the form and the description of saved ones. */
import type { components } from '#lib/api/schema.d.ts';

export type Rules = components['schemas']['Rules'];
export type Condition = components['schemas']['Condition'];
export type Field = components['schemas']['Field'];
export type Op = components['schemas']['Op'];

export const FIELDS: Record<Field, string> = {
	author: 'Author',
	narrator: 'Narrator',
	series: 'Series',
	genre: 'Genre',
	format: 'Format',
	language: 'Language',
	year: 'Year published',
	added: 'Date added',
	progress: 'Your progress'
};

const IS: [Op, string][] = [
	['is', 'is'],
	['is_not', 'is not']
];

export function operators(field: Field): [Op, string][] {
	if (field === 'year') return [...IS, ['before', 'is before'], ['after', 'is after']];
	if (field === 'added')
		return [
			['within_days', 'in the last (days)'],
			['after', 'is after'],
			['before', 'is before']
		];
	return IS;
}

export const CHOICES: Partial<Record<Field, [string, string][]>> = {
	format: [
		['audiobook', 'Audiobook'],
		['ebook', 'Ebook']
	],
	progress: [
		['not_started', 'Not started'],
		['in_progress', 'In progress'],
		['finished', 'Finished']
	]
};

export function condition(field: Field = 'author'): Condition {
	const op = operators(field)[0]?.[0] ?? 'is';
	return { field, op, value: CHOICES[field]?.[0]?.[0] ?? '' };
}

export function describe({ field, op, value }: Condition): string {
	if (field === 'added' && op === 'within_days') return `Added in the last ${value} days`;
	const comparison = operators(field).find((o) => o[0] === op)?.[1] ?? op;
	const shown = CHOICES[field]?.find((c) => c[0] === value)?.[1] ?? value;
	return `${FIELDS[field]} ${comparison} ${shown}`;
}

/** All the rules in one sentence, groups in brackets. */
export function summary(rules: Rules): string {
	const join = (match: Rules['match']) => (match === 'all' ? ' and ' : ' or ');
	const parts = [
		...(rules.conditions ?? []).map(describe),
		...(rules.groups ?? []).map((g) => `(${g.conditions.map(describe).join(join(g.match))})`)
	];
	return parts.join(join(rules.match));
}
