/**
 * The browser's half of passkeys. The server speaks JSON with binary values as base64url,
 * and `navigator.credentials` wants bytes.
 */

const decode = (text: string) =>
	Uint8Array.from(atob(text.replaceAll('-', '+').replaceAll('_', '/')), (c) => c.charCodeAt(0));

const encode = (bytes: ArrayBuffer) =>
	btoa(Array.from(new Uint8Array(bytes), (b) => String.fromCharCode(b)).join(''))
		.replaceAll('+', '-')
		.replaceAll('/', '_')
		.replace(/=+$/, '');

type Described = { id: string; type: PublicKeyCredentialType };
const described = (list: Described[] = []) => list.map((c) => ({ ...c, id: decode(c.id) }));

/** Browsers name a refusal and a timeout the same way, on purpose. */
function explain(error: unknown): Error {
	const name = error instanceof DOMException ? error.name : '';
	if (name === 'InvalidStateError') {
		return new Error('This device already has a passkey for your account.');
	}
	if (name === 'NotAllowedError' || name === 'AbortError') {
		return new Error('No passkey was used: it was cancelled or took too long. Try again.');
	}
	return new Error(
		"The browser couldn't use a passkey here. Your device needs a screen lock or a security key."
	);
}

export const supported = () => typeof window !== 'undefined' && 'PublicKeyCredential' in window;

/** Makes a passkey from the server's options. The result goes back to the server. */
export async function createPasskey(options: unknown): Promise<Record<string, never>> {
	// The server's own options, which the API describes only as an object.
	const given = options as PublicKeyCredentialCreationOptions & {
		challenge: string;
		user: PublicKeyCredentialUserEntity & { id: string };
		excludeCredentials?: Described[];
	};
	const publicKey: PublicKeyCredentialCreationOptions = {
		...given,
		challenge: decode(given.challenge),
		user: { ...given.user, id: decode(given.user.id) },
		excludeCredentials: described(given.excludeCredentials)
	};
	let made: PublicKeyCredential;
	try {
		made = (await navigator.credentials.create({ publicKey })) as PublicKeyCredential;
	} catch (error) {
		throw explain(error);
	}
	const response = made.response as AuthenticatorAttestationResponse;
	return {
		id: made.id,
		rawId: encode(made.rawId),
		type: made.type,
		response: {
			attestationObject: encode(response.attestationObject),
			clientDataJSON: encode(response.clientDataJSON)
		},
		extensions: {}
	} as object as Record<string, never>;
}

/** Signs the server's challenge with a passkey the person chooses. */
export async function usePasskey(options: unknown): Promise<Record<string, never>> {
	const given = options as Omit<PublicKeyCredentialRequestOptions, 'challenge'> & {
		challenge: string;
		allowCredentials?: Described[];
	};
	const publicKey: PublicKeyCredentialRequestOptions = {
		...given,
		challenge: decode(given.challenge),
		allowCredentials: described(given.allowCredentials)
	};
	let used: PublicKeyCredential;
	try {
		used = (await navigator.credentials.get({ publicKey })) as PublicKeyCredential;
	} catch (error) {
		throw explain(error);
	}
	const response = used.response as AuthenticatorAssertionResponse;
	return {
		id: used.id,
		rawId: encode(used.rawId),
		type: used.type,
		response: {
			authenticatorData: encode(response.authenticatorData),
			clientDataJSON: encode(response.clientDataJSON),
			signature: encode(response.signature),
			userHandle: response.userHandle ? encode(response.userHandle) : null
		},
		extensions: {}
	} as object as Record<string, never>;
}
