// WebAuthn for the app: the browser's JSON forms of a passkey's options
// and credentials, as the old page uses them (`PublicKeyCredential.parseCreationOptionsFromJSON`,
// `parseRequestOptionsFromJSON` and the credential's `toJSON()`). No DOM at import.

/** Whether this browser makes and uses passkeys with the JSON forms. */
export function passkeysSupported(): boolean {
  const pkc = (globalThis as { PublicKeyCredential?: Partial<typeof PublicKeyCredential> }).PublicKeyCredential;
  return (
    typeof navigator !== 'undefined' &&
    typeof navigator.credentials?.create === 'function' &&
    typeof pkc?.parseRequestOptionsFromJSON === 'function' &&
    typeof pkc.parseCreationOptionsFromJSON === 'function'
  );
}

function json(credential: Credential | null): Record<string, unknown> {
  if (!(credential instanceof PublicKeyCredential)) throw new Error('no passkey credential');
  return credential.toJSON() as unknown as Record<string, unknown>;
}

/** A new passkey for `publicKey` (a registration's options JSON): the credential's `toJSON()`. */
export async function createPasskey(publicKey: Readonly<Record<string, unknown>>): Promise<Record<string, unknown>> {
  const options = PublicKeyCredential.parseCreationOptionsFromJSON(
    publicKey as unknown as PublicKeyCredentialCreationOptionsJSON,
  );
  return json(await navigator.credentials.create({ publicKey: options }));
}

/** A passkey's assertion for `publicKey` (a sign-in's options JSON): its `toJSON()`. */
export async function getPasskey(publicKey: Readonly<Record<string, unknown>>): Promise<Record<string, unknown>> {
  const options = PublicKeyCredential.parseRequestOptionsFromJSON(
    publicKey as unknown as PublicKeyCredentialRequestOptionsJSON,
  );
  return json(await navigator.credentials.get({ publicKey: options }));
}
