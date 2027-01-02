/**
 * WebAuthn helpers for passkey login and registration (docs/api.md,
 * "Passkey"). The server speaks base64url JSON (the WebAuthn JSON mapping);
 * the browser API wants ArrayBuffers, so these functions translate between
 * the two and wrap the start/finish endpoint pairs.
 */
import type { ApiClient } from "./client";
import type { LoginResponse, Passkey } from "./types";

export interface PublicKeyCredentialDescriptorJSON {
  id: string;
  type: PublicKeyCredentialType;
  transports?: AuthenticatorTransport[];
}

export interface PublicKeyCredentialCreationOptionsJSON {
  challenge: string;
  rp: { name: string; id?: string };
  user: { id: string; name: string; displayName: string };
  pubKeyCredParams: PublicKeyCredentialParameters[];
  timeout?: number;
  excludeCredentials?: PublicKeyCredentialDescriptorJSON[];
  authenticatorSelection?: AuthenticatorSelectionCriteria;
  attestation?: AttestationConveyancePreference;
}

export interface PublicKeyCredentialRequestOptionsJSON {
  challenge: string;
  rpId?: string;
  timeout?: number;
  allowCredentials?: PublicKeyCredentialDescriptorJSON[];
  userVerification?: UserVerificationRequirement;
}

/** POST /api/v1/auth/passkey/register/start */
export interface PasskeyRegistrationStart {
  challenge_id: string;
  options: PublicKeyCredentialCreationOptionsJSON;
}

/** POST /api/v1/auth/passkey/authenticate/start */
export interface PasskeyAuthenticationStart {
  challenge_id: string;
  options: PublicKeyCredentialRequestOptionsJSON;
}

export interface RegistrationResponseJSON {
  id: string;
  rawId: string;
  type: string;
  authenticatorAttachment?: string;
  clientExtensionResults: AuthenticationExtensionsClientOutputs;
  response: {
    clientDataJSON: string;
    attestationObject: string;
    transports?: string[];
  };
}

export interface AuthenticationResponseJSON {
  id: string;
  rawId: string;
  type: string;
  authenticatorAttachment?: string;
  clientExtensionResults: AuthenticationExtensionsClientOutputs;
  response: {
    clientDataJSON: string;
    authenticatorData: string;
    signature: string;
    userHandle?: string;
  };
}

/** base64url (no padding) to ArrayBuffer. */
export function base64urlToBuffer(value: string): ArrayBuffer {
  const base64 = value.replace(/-/g, "+").replace(/_/g, "/");
  const padded = base64 + "=".repeat((4 - (base64.length % 4)) % 4);
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes.buffer;
}

/** ArrayBuffer to base64url (no padding). */
export function bufferToBase64url(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function toCreationOptions(
  json: PublicKeyCredentialCreationOptionsJSON,
): PublicKeyCredentialCreationOptions {
  const options: PublicKeyCredentialCreationOptions = {
    challenge: base64urlToBuffer(json.challenge),
    rp: json.rp,
    user: { ...json.user, id: base64urlToBuffer(json.user.id) },
    pubKeyCredParams: json.pubKeyCredParams,
  };
  if (json.timeout !== undefined) options.timeout = json.timeout;
  if (json.excludeCredentials) {
    options.excludeCredentials = json.excludeCredentials.map((descriptor) => ({
      ...descriptor,
      id: base64urlToBuffer(descriptor.id),
    }));
  }
  if (json.authenticatorSelection) options.authenticatorSelection = json.authenticatorSelection;
  if (json.attestation) options.attestation = json.attestation;
  return options;
}

export function toRequestOptions(
  json: PublicKeyCredentialRequestOptionsJSON,
): PublicKeyCredentialRequestOptions {
  const options: PublicKeyCredentialRequestOptions = {
    challenge: base64urlToBuffer(json.challenge),
  };
  if (json.rpId !== undefined) options.rpId = json.rpId;
  if (json.timeout !== undefined) options.timeout = json.timeout;
  if (json.userVerification !== undefined) options.userVerification = json.userVerification;
  if (json.allowCredentials) {
    options.allowCredentials = json.allowCredentials.map((descriptor) => ({
      ...descriptor,
      id: base64urlToBuffer(descriptor.id),
    }));
  }
  return options;
}

export function serializeRegistrationCredential(
  credential: PublicKeyCredential,
): RegistrationResponseJSON {
  const response = credential.response as AuthenticatorAttestationResponse;
  const transports =
    typeof response.getTransports === "function" ? response.getTransports() : undefined;
  return {
    id: credential.id,
    rawId: bufferToBase64url(credential.rawId),
    type: credential.type,
    ...(credential.authenticatorAttachment
      ? { authenticatorAttachment: credential.authenticatorAttachment }
      : {}),
    clientExtensionResults: credential.getClientExtensionResults(),
    response: {
      clientDataJSON: bufferToBase64url(response.clientDataJSON),
      attestationObject: bufferToBase64url(response.attestationObject),
      ...(transports ? { transports } : {}),
    },
  };
}

export function serializeAuthenticationCredential(
  credential: PublicKeyCredential,
): AuthenticationResponseJSON {
  const response = credential.response as AuthenticatorAssertionResponse;
  return {
    id: credential.id,
    rawId: bufferToBase64url(credential.rawId),
    type: credential.type,
    ...(credential.authenticatorAttachment
      ? { authenticatorAttachment: credential.authenticatorAttachment }
      : {}),
    clientExtensionResults: credential.getClientExtensionResults(),
    response: {
      clientDataJSON: bufferToBase64url(response.clientDataJSON),
      authenticatorData: bufferToBase64url(response.authenticatorData),
      signature: bufferToBase64url(response.signature),
      ...(response.userHandle ? { userHandle: bufferToBase64url(response.userHandle) } : {}),
    },
  };
}

/** Feature-detect WebAuthn; browsers without it hide the passkey button. */
export function webAuthnSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.PublicKeyCredential === "function" &&
    typeof navigator.credentials !== "undefined"
  );
}

/**
 * Whether the page runs in a secure context. WebAuthn only works over
 * HTTPS or localhost; on plain-HTTP pages `navigator.credentials` calls
 * fail even when the browser has the API. Callers use this to show the
 * right hint instead of a generic failure.
 */
export function webAuthnSecureContext(): boolean {
  return typeof window !== "undefined" && window.isSecureContext === true;
}

/**
 * Register a new passkey for the signed-in user: start → navigator.credentials.create
 * → finish. Returns the created credential record; the caller refetches the list.
 */
export async function registerPasskey(api: ApiClient, name: string): Promise<Passkey> {
  const start = await api.post<PasskeyRegistrationStart>(
    "/api/v1/auth/passkey/register/start",
    { name },
  );
  const credential = await navigator.credentials.create({
    publicKey: toCreationOptions(start.options),
  });
  if (!credential) throw new Error("passkey registration was cancelled");
  return api.post<Passkey>("/api/v1/auth/passkey/register/finish", {
    challenge_id: start.challenge_id,
    name,
    credential: serializeRegistrationCredential(credential as PublicKeyCredential),
  });
}

/**
 * Sign in with a passkey: start → navigator.credentials.get → finish.
 * The finish response can still ask for a 2FA code (status
 * "two_factor_required"), exactly like password login.
 */
export async function authenticateWithPasskey(api: ApiClient): Promise<LoginResponse> {
  const start = await api.post<PasskeyAuthenticationStart>(
    "/api/v1/auth/passkey/authenticate/start",
    {},
  );
  const credential = await navigator.credentials.get({
    publicKey: toRequestOptions(start.options),
  });
  if (!credential) throw new Error("passkey login was cancelled");
  return api.post<LoginResponse>("/api/v1/auth/passkey/authenticate/finish", {
    challenge_id: start.challenge_id,
    credential: serializeAuthenticationCredential(credential as PublicKeyCredential),
  });
}
