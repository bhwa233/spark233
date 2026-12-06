import { WorkerEntrypoint } from 'cloudflare:workers';
import { cleanImages, getImage, putImage, readClipboard, writeClipboard } from './clipboard.mjs';
import { digest, json, readJson, RequestError, requireValue, secret, space, uuid, validateWrappedKey } from './protocol.mjs';
import { readRecords, writeRecord } from './records.mjs';

const hour = 3_600_000;
const pairWindow = 10 * 60_000; // Limit exposure of a one-time credential that can enroll a device.
const pairAttempts = 5; // Six digits can be guessed. Cap guesses per issued code across all clients.
const pairPattern = /^[0-9]{6}$/;
const tokenPattern = /^[A-Za-z0-9_-]{43}$/;
const imagePath = /^\/v1\/images\/([^/]+)\/(original|thumbnail)$/;

function randomPairCode() {
  const size = 1_000_000;
  const unbiasedRange = Math.floor(2 ** 32 / size) * size;
  const sample = new Uint32Array(1);
  do { crypto.getRandomValues(sample); } while (sample[0] >= unbiasedRange);
  return String(sample[0] % size).padStart(6, '0');
}

async function pairingHash(code, secretValue) {
  if (!secretValue) throw new Error('PAIRING_SECRET is not configured');
  // A plain hash would let a database export be searched for the short code offline.
  const encoder = new TextEncoder();
  const key = await crypto.subtle.importKey('raw', encoder.encode(secretValue),
    { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(code))).toHex();
}

async function issuePairing({ DB: db, PAIRING_SECRET: secretValue }) {
  for (;;) {
    const code = randomPairCode();
    const hash = await pairingHash(code, secretValue);
    const expiresAt = Date.now() + pairWindow;
    const [, issued] = await db.batch([
      db.prepare('DELETE FROM pairing WHERE NOT EXISTS (SELECT 1 FROM pairing WHERE code_hash = ?)').bind(hash),
      db.prepare('INSERT INTO pairing (code_hash, expires_at) VALUES (?, ?) ON CONFLICT (code_hash) DO NOTHING')
        .bind(hash, expiresAt),
    ]);
    if (issued.meta.changes === 1) return json({ code, expiresAt });
  }
}

const selectWrappedKey = 'SELECT wrapped_key FROM space WHERE id = ?';

async function checkPairing({ DB: db, PAIRING_SECRET: secretValue }, request) {
  const { code } = await readJson(request);
  requireValue(typeof code === 'string' && pairPattern.test(code));
  const hash = await pairingHash(code, secretValue);
  const now = Date.now();
  const [, match, key] = await db.batch([
    db.prepare(`UPDATE pairing SET failed_attempts = failed_attempts + 1
      WHERE code_hash <> ? AND consumed_at IS NULL AND expires_at > ? AND failed_attempts < ?`)
      .bind(hash, now, pairAttempts),
    db.prepare(`SELECT 1 FROM pairing
      WHERE code_hash = ? AND consumed_at IS NULL AND expires_at > ? AND failed_attempts < ?`)
      .bind(hash, now, pairAttempts),
    db.prepare(selectWrappedKey).bind(space),
  ]);
  requireValue(match.results.length === 1, 'invalid_pairing_code', 401);
  requireValue(key.results.length === 1, 'space_not_initialized', 404);
  return json({ space, wrapped: JSON.parse(key.results[0].wrapped_key) });
}

async function pair({ DB: db, PAIRING_SECRET: secretValue }, request) {
  const { code, name, expectedCipher } = await readJson(request);
  requireValue(typeof code === 'string' && pairPattern.test(code)
    && typeof name === 'string' && name.trim() && typeof expectedCipher === 'string');
  const token = secret();
  const id = crypto.randomUUID();
  const now = Date.now();
  const hash = await pairingHash(code, secretValue);
  // The new flow checks the code before unwrapping. Claim it only if that wrapper is still current.
  const [claim] = await db.batch([
    db.prepare(`UPDATE pairing SET consumed_at = ?
      WHERE code_hash = ? AND consumed_at IS NULL AND expires_at > ? AND failed_attempts < ?
        AND EXISTS (SELECT 1 FROM space WHERE id = ? AND json_extract(wrapped_key, '$.cipher') = ?)`)
      .bind(now, hash, now, pairAttempts, space, expectedCipher),
    db.prepare(`INSERT INTO device (id, name, token_hash, paired_at)
      SELECT ?, ?, ?, ? WHERE changes() = 1`).bind(id, name, await digest(token), now),
  ]);
  requireValue(claim.meta.changes === 1, 'invalid_pairing_code', 401);
  return json({ id, token });
}

async function publicFetch(request, env) {
  const { pathname, searchParams } = new URL(request.url);
  const { method } = request;
  const token = request.headers.get('Authorization')?.match(/^Bearer (\S+)$/)?.[1];
  requireValue(token && tokenPattern.test(token), 'unauthorized', 401);
  const device = await env.DB.prepare('SELECT id FROM device WHERE token_hash = ? AND revoked_at IS NULL')
    .bind(await digest(token)).first();
  requireValue(device, 'unauthorized', 401);
  if (pathname === '/v1/records' && method === 'GET') return readRecords(env.DB, searchParams);
  if (pathname === '/v1/records' && method === 'POST') return writeRecord(env.DB, await readJson(request));
  if (pathname === '/v1/clipboard' && method === 'POST') return writeClipboard(env.DB, device.id, await readJson(request));
  if (pathname === '/v1/device' && method === 'DELETE') {
    await env.DB.prepare('UPDATE device SET revoked_at = ? WHERE id = ?').bind(Date.now(), device.id).run();
    return json({ revoked: true });
  }
  const image = pathname.match(imagePath);
  if (image && uuid.test(image[1]) && method === 'PUT') return putImage(env, device.id, image[1], image[2], request);
  return json({ error: 'not_found' }, 404);
}

async function internalFetch(request, env) {
  const { pathname, searchParams } = new URL(request.url);
  const { method } = request;
  const db = env.DB;
  if (pathname === '/v1/pairing' && method === 'POST') return issuePairing(env);
  if (pathname === '/v1/pairing/check' && method === 'POST') return checkPairing(env, request);
  if (pathname === '/v1/pairing/redeem' && method === 'POST') return pair(env, request);
  if (pathname === '/v1/key' && method === 'GET') {
    const row = await db.prepare(selectWrappedKey).bind(space).first();
    requireValue(row, 'space_not_initialized', 404);
    return json({ space, wrapped: JSON.parse(row.wrapped_key) });
  }
  if (pathname === '/v1/key' && method === 'POST') {
    const { wrapped } = await readJson(request);
    validateWrappedKey(wrapped);
    const [, key] = await db.batch([
      db.prepare('INSERT INTO space (id, wrapped_key) VALUES (?, ?) ON CONFLICT (id) DO NOTHING')
        .bind(space, JSON.stringify(wrapped)),
      db.prepare(selectWrappedKey).bind(space),
    ]);
    return json({ space, wrapped: JSON.parse(key.results[0].wrapped_key) });
  }
  if (pathname === '/v1/key' && method === 'PUT') {
    const { previous, wrapped } = await readJson(request);
    validateWrappedKey(previous);
    validateWrappedKey(wrapped);
    requireValue(previous.keyId === wrapped.keyId);
    const result = await db.prepare(`UPDATE space SET wrapped_key = ?
      WHERE id = ? AND json_extract(wrapped_key, '$.cipher') = ?`)
      .bind(JSON.stringify(wrapped), space, previous.cipher).run();
    requireValue(result.meta.changes, 'key_changed', 409);
    return json({ updated: true });
  }
  if (pathname === '/v1/devices' && method === 'GET') {
    const devices = await db.prepare('SELECT id, name, paired_at AS pairedAt, revoked_at AS revokedAt FROM device ORDER BY paired_at').all();
    return json({ devices: devices.results });
  }
  if (pathname.startsWith('/v1/devices/') && method === 'DELETE') {
    const id = pathname.slice('/v1/devices/'.length);
    requireValue(uuid.test(id));
    await db.prepare('UPDATE device SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL').bind(Date.now(), id).run();
    return json({ revoked: true });
  }
  if (pathname === '/v1/notes' && method === 'GET') return readRecords(db, searchParams, true);
  if (pathname === '/v1/clipboard' && method === 'GET') return readClipboard(db, searchParams);
  const image = pathname.match(imagePath);
  if (image && uuid.test(image[1]) && method === 'GET') return getImage(env, image[1], image[2]);
  return json({ error: 'not_found' }, 404);
}

async function handle(handler, request, env) {
  try {
    return await handler(request, env);
  } catch (error) {
    if (error instanceof RequestError) return json({ error: error.message }, error.status);
    if (/SQLITE_TOOBIG|string or blob too big/i.test(error?.message ?? ''))
      return json({ error: 'cipher_too_large' }, 413);
    // D1 errors may describe bound data. Keep request bodies and credentials out of logs.
    console.error('Pane sync request failed', request.method, error?.name);
    return json({ error: 'sync_unavailable' }, 500);
  }
}

export class PaneSyncSite extends WorkerEntrypoint {
  fetch(request) {
    return handle(internalFetch, request, this.env);
  }
}

export default {
  fetch(request, env) {
    return handle(publicFetch, request, env);
  },
  async scheduled(event, env) {
    const now = event.scheduledTime;
    const older = now - Number(env.SYNC_RETENTION_DAYS) * 24 * hour;
    await env.DB.batch([
      env.DB.prepare(`UPDATE space SET compacted_through = max(compacted_through,
        coalesce((SELECT max(version) FROM change_log WHERE created_at < ?), 0))`).bind(older),
      env.DB.prepare('DELETE FROM change_log WHERE version <= (SELECT compacted_through FROM space)'),
      env.DB.prepare(`DELETE FROM record WHERE kind = 'note' AND entity IN (
        SELECT entity FROM record WHERE kind = 'note' AND field = 'content' AND cipher IS NULL
          AND version <= (SELECT compacted_through FROM space)
      )`),
      env.DB.prepare('DELETE FROM clipboard_operation WHERE created_at < ?').bind(older),
      env.DB.prepare('DELETE FROM pairing WHERE expires_at <= ?').bind(now),
    ]);
    await cleanImages(env, now - Number(env.ORPHAN_RETENTION_HOURS) * hour);
  },
};
