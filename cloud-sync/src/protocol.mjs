export const space = 'pane';
export const pageSize = 8; // Keep pages of near-limit D1 rows within the Worker's memory budget.
export const maxCipherBytes = 2_000_000; // D1 string, BLOB and row limit in bytes.
export const clipboardLimit = 200;
export const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;
const responseHeaders = {
  'cache-control': 'private, no-store',
  'x-content-type-options': 'nosniff',
};

export class RequestError extends Error {
  constructor(status, code) {
    super(code);
    this.status = status;
  }
}

export function requireValue(condition, code = 'invalid_request', status = 400) {
  if (!condition) throw new RequestError(status, code);
}

export function json(body, status = 200) {
  return Response.json(body, { status, headers: responseHeaders });
}

export async function readJson(request) {
  try {
    const value = await request.json();
    requireValue(value && typeof value === 'object' && !Array.isArray(value));
    return value;
  } catch (error) {
    if (error instanceof SyntaxError) throw new RequestError(400, 'invalid_json');
    throw error;
  }
}

export function decode(value) {
  requireValue(typeof value === 'string');
  requireValue(Math.floor(value.length * 3 / 4) <= maxCipherBytes + 2, 'cipher_too_large', 413);
  let bytes;
  try {
    bytes = Uint8Array.fromBase64(value, { lastChunkHandling: 'strict' });
  } catch (error) {
    if (error instanceof SyntaxError) throw new RequestError(400, 'invalid_cipher');
    throw error;
  }
  requireValue(bytes.length <= maxCipherBytes, 'cipher_too_large', 413);
  requireValue(bytes.length > 0, 'invalid_cipher');
  return bytes;
}

export function encode(hex) {
  return hex === null ? null : Uint8Array.fromHex(hex).toBase64();
}

export function integer(value) {
  return Number.isSafeInteger(value) && value >= 0;
}

export async function digest(value) {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
  return new Uint8Array(hash).toHex();
}

export function secret() {
  return crypto.getRandomValues(new Uint8Array(32)).toBase64({ alphabet: 'base64url', omitPadding: true });
}

export function validateWrappedKey(wrapped) {
  requireValue(wrapped && wrapped.format === 1 && uuid.test(wrapped.keyId)
    && integer(wrapped.iterations) && wrapped.iterations >= 600_000);
  requireValue(decode(wrapped.salt).length === 16 && decode(wrapped.cipher).length === 60);
}

export function binary(body, length) {
  const headers = new Headers(responseHeaders);
  headers.set('content-type', 'application/octet-stream');
  headers.set('content-length', length);
  return new Response(body, { headers });
}
