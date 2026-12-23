import createClient from 'openapi-fetch';
import { session } from '#lib/session.svelte.ts';
import type { components, paths } from './schema.d.ts';

type Schemas = components['schemas'];
export type WorkSummary = Schemas['WorkSummary'];
export type WorkDetail = Schemas['WorkDetail'];
export type Edition = Schemas['Edition'];
export type Chapter = Schemas['Chapter'];
export type Progress = Schemas['Progress'];
export type Library = Schemas['Library'];
export type Job = Schemas['Job'];
export type User = Schemas['User'];
export type Cover = Schemas['Cover'];

export class ApiError extends Error {
	constructor(
		message: string,
		readonly code: string,
		readonly status: number
	) {
		super(message);
	}
}

/** Adds the access token, and renews it once if the server says it expired. */
async function authorizedFetch(request: Request): Promise<Response> {
	await session.start();
	const send = (copy: Request) => {
		if (session.token) copy.headers.set('authorization', `Bearer ${session.token}`);
		return fetch(copy);
	};
	const response = await send(request.clone());
	if (response.status !== 401 || !session.user) return response;
	return (await session.refresh()) ? send(request) : response;
}

export const api = createClient<paths>({ baseUrl: '/', fetch: authorizedFetch });

/** Returns the data of a call, or throws an error worth showing to a person. */
export async function ok<T>(
	call: Promise<{ data?: T; error?: unknown; response: Response }>
): Promise<T> {
	let result;
	try {
		result = await call;
	} catch {
		throw new ApiError(
			"The server can't be reached. Check your connection and try again.",
			'offline',
			0
		);
	}
	if (result.response.ok) return result.data as T;
	throw toError(result.error, result.response.status);
}

export function toError(body: unknown, status: number): ApiError {
	const detail = (body as { error?: { code?: string; message?: string } } | undefined)?.error;
	return new ApiError(
		detail?.message ?? 'The server gave an answer this page does not understand.',
		detail?.code ?? 'unknown',
		status
	);
}

export function messageOf(error: unknown): string {
	return error instanceof Error ? error.message : 'Something went wrong. Try again.';
}
