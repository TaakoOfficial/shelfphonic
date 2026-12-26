import createClient from 'openapi-fetch';
import { session } from '#lib/session.svelte.ts';
import type { components, paths } from './schema.d.ts';

type Schemas = components['schemas'];
export type WorkSummary = Schemas['WorkSummary'];
export type WorkDetail = Schemas['WorkDetail'];
export type Edition = Schemas['Edition'];
export type Book = Schemas['Book'];
export type BookClip = Schemas['BookClip'];
export type Annotation = Schemas['Annotation'];
export type Anchor = Schemas['Anchor'];
export type Font = Schemas['Font'];
export type Goals = Schemas['Goals'];
export type ReadingTime = Schemas['ReadingTime'];
export type Colour = Schemas['Colour'];
export type ReadingProgress = Schemas['ReadingProgress'];
export type Chapter = Schemas['Chapter'];
export type AudiobookView = Schemas['AudiobookView'];
export type AudioJob = Schemas['AudioJob'];
export type MadeFiles = Schemas['MadeFiles'];
export type Progress = Schemas['Progress'];
export type Library = Schemas['Library'];
export type NewS3 = Schemas['NewS3'];
export type NewWebDav = Schemas['NewWebDav'];
export type Job = Schemas['Job'];
export type Dashboard = Schemas['Report'];
export type ActivePlayback = Schemas['ActivePlayback'];
export type User = Schemas['User'];
export type TwoFactorStatus = Schemas['TwoFactorStatus'];
export type TwoFactorSetup = Schemas['TwoFactorSetup'];
export type OwnSignIn = Schemas['OwnSignIn'];
export type Cover = Schemas['Cover'];
export type Match = Schemas['Match'];
export type SourceSetting = Schemas['SourceSetting'];
export type RatingSuggestion = Schemas['RatingSuggestion'];
export type MatchStatus = Schemas['MatchStatus'];
export type MatchRun = Schemas['MatchRun'];
export type MatchItem = Schemas['MatchItem'];
export type MatchItemPage = Schemas['MatchItemPage'];
export type LookupField = Schemas['LookupField'];
export type ListeningReport = Schemas['ListeningReport'];
export type Mark = Schemas['Bookmark'];
export type List = Schemas['List'];
export type ListDetail = Schemas['ListDetail'];
export type ImportReport = Schemas['ImportReport'];
export type Podcast = Schemas['Podcast'];
export type Episode = Schemas['Episode'];
export type EpisodeDetail = Schemas['EpisodeDetail'];
export type NoteBlock = Schemas['NoteBlock'];
export type EpisodeListening = Schemas['EpisodeListening'];
export type WorkPage = Schemas['WorkPage'];
export type ContentProvider = Schemas['ContentProviderInfo'];
export type ContentResults = Schemas['ContentResults'];
export type Destination = Schemas['Destination'];
export type QueuedBook = Schemas['QueuedBook'];
export type BookRequest = Schemas['BookRequest'];
export type RequestCandidate = Schemas['RequestCandidate'];
export type Plugin = Schemas['Plugin'];
export type PluginSetting = Schemas['Setting'];
export type PluginMatch = Schemas['PluginMatch'];
export type MetadataSource = Schemas['MetadataSource'];
export type ImportPreview = Schemas['ImportPreview'];

export class ApiError extends Error {
	constructor(
		message: string,
		readonly code: string,
		readonly status: number
	) {
		super(message);
	}
}

/** No connection, or a proxy answering for a server that is down. */
export function unreachable(error: unknown): boolean {
	return error instanceof ApiError && [0, 502, 503, 504].includes(error.status);
}

/** Adds the access token, and renews it once if the server says it expired. */
async function authorizedFetch(request: Request): Promise<Response> {
	await session.start();
	const asked = session.user?.id;
	const send = (copy: Request) => {
		if (session.token) copy.headers.set('authorization', `Bearer ${session.token}`);
		return fetch(copy);
	};
	const response = await send(request.clone());
	if (response.status !== 401 || !asked) return response;
	// Tabs share a cookie. If someone else has signed in since, this is not theirs to send.
	return (await session.refresh()) && session.user?.id === asked ? send(request) : response;
}

export const api = createClient<paths>({ baseUrl: '/', fetch: authorizedFetch });

/** Returns the data of a call, or throws an error worth showing to a person. */
export async function ok<T>(
	call: Promise<{ data?: T; error?: unknown; response: Response }>
): Promise<T> {
	let result;
	try {
		result = await call;
	} catch (error) {
		if (error instanceof ApiError) throw error;
		throw new ApiError(
			"The server can't be reached. Check your connection and try again.",
			'offline',
			0
		);
	}
	if (result.response.ok) return result.data as T;
	throw toError(result.error, result.response.status);
}

/** Sends a file as it is. The generated client would hold all of it in memory. */
export async function upload<T>(path: string, file: File): Promise<T> {
	const send = () =>
		fetch(path, {
			method: 'POST',
			headers: {
				authorization: `Bearer ${session.token}`,
				'content-type': 'application/octet-stream'
			},
			body: file
		});
	const answer = async () => {
		await session.start();
		const asked = session.user?.id;
		let response = await send();
		if (response.status === 401 && (await session.refresh()) && session.user?.id === asked) {
			response = await send();
		}
		// A proxy in front may answer with a page of its own.
		const body: unknown = await response.json().catch(() => undefined);
		if (response.status === 413) {
			throw new ApiError(
				'The proxy in front of the server refuses files this large. Raise its limit, or connect to the server directly.',
				'too_large',
				413
			);
		}
		return response.ok ? { data: body as T, response } : { error: body, response };
	};
	return ok(answer());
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
