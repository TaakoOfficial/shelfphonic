import { ApiError, messageOf } from '#lib/api/client.ts';

/** Shows the server's own explanation on error pages. */
export function handleError({
	error,
	status,
	message
}: {
	error: unknown;
	status: number;
	message: string;
}) {
	if (error instanceof ApiError) return { message: error.message, code: error.code };
	if (status === 404) return { message: 'That address does not lead anywhere.' };
	console.error(error);
	return { message: message === 'Internal Error' ? messageOf(error) : message };
}
