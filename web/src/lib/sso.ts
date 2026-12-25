/** What the server says about a trip to the sign-in provider, in words for a person. */
const messages: Record<string, string> = {
	off: "Signing in with a provider isn't available on this server right now.",
	unreachable: "The sign-in provider can't be reached. Try again later, or use your password.",
	expired: 'That took too long, or started in another browser. Try again.',
	cancelled: 'The sign-in provider did not sign you in.',
	failed: "The sign-in provider's answer couldn't be accepted. The server log has the reason.",
	not_linked:
		'No account here is linked to that one. Sign in another way, then link it under Settings, Your account.',
	disabled: 'This account is turned off. Ask an administrator.',
	taken: 'That provider account is already linked to another account here.',
	too_many: 'Too many failed attempts. Wait ten minutes and try again.',
	full: 'This server has as many accounts as it may. Ask an administrator.'
};

export function problemWith(result: string | null): string {
	if (!result || result === 'linked' || result === 'code') return '';
	return messages[result] ?? 'Signing in with the provider failed. Try again.';
}
