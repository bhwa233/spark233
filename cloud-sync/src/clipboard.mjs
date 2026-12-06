import { binary, clipboardLimit, decode, encode, integer, json, pageSize, requireValue, uuid } from './protocol.mjs';

export async function writeClipboard(db, device, input) {
  const { id, entry, copiedAt, move, cipher, objectId = null } = input;
  requireValue(uuid.test(id) && uuid.test(entry) && integer(copiedAt) && typeof move === 'boolean');
  requireValue(objectId === null || uuid.test(objectId));
  const bytes = move ? null : decode(cipher).buffer;
  const now = Date.now();
  const exists = move
    ? 'EXISTS (SELECT 1 FROM clipboard WHERE id = ?2 AND device_id = ?3)'
    : `(?5 IS NULL OR EXISTS (SELECT 1 FROM image_upload WHERE id = ?5 AND device_id = ?3
          AND retired = 0 AND original = 1 AND thumbnail = 1))`;
  const eligible = db.prepare(`INSERT INTO clipboard_operation (id, entry_id, created_at)
    SELECT ?1, ?2, ?4 WHERE ${exists} ON CONFLICT (id) DO NOTHING`);
  const statement = move
    ? db.prepare(`UPDATE clipboard SET copied_at = ?3, operation_id = ?4
        WHERE id = ?1 AND device_id = ?2 AND changes() = 1 AND copied_at <= ?3`)
      .bind(entry, device, copiedAt, id)
    : db.prepare(`INSERT INTO clipboard (id, cipher, object_id, device_id, copied_at, operation_id)
        SELECT ?, ?, ?, ?, ?, ? WHERE changes() = 1
        ON CONFLICT (id) DO NOTHING`).bind(entry, bytes, objectId, device, copiedAt, id);
  const [, , , receipt] = await db.batch([
    move ? eligible.bind(id, entry, device, now) : eligible.bind(id, entry, device, now, objectId),
    statement,
    db.prepare(`DELETE FROM clipboard WHERE id IN (
      SELECT id FROM clipboard ORDER BY copied_at DESC, operation_id DESC LIMIT -1 OFFSET ?
    )`).bind(clipboardLimit),
    db.prepare('SELECT entry_id FROM clipboard_operation WHERE id = ?').bind(id),
  ]);
  if (!receipt.results[0]) return json({ error: move ? 'clipboard_evicted' : 'image_incomplete' }, 409);
  return json({ entry: receipt.results[0].entry_id });
}

export async function readClipboard(db, query) {
  const before = query.get('before');
  const operation = query.get('operation');
  requireValue(before === null || (integer(Number(before)) && uuid.test(operation)));
  const rows = await db.prepare(`SELECT id, hex(cipher) AS cipher, object_id AS objectId,
      device_id AS deviceId, copied_at AS copiedAt, operation_id AS operationId FROM clipboard
    WHERE ?1 IS NULL OR (copied_at, operation_id) < (?1, ?2)
    ORDER BY copied_at DESC, operation_id DESC LIMIT ?3`)
    .bind(before === null ? null : Number(before), operation, pageSize).all();
  return json({ entries: rows.results.map(row => ({ ...row, cipher: encode(row.cipher) })),
    more: rows.results.length === pageSize });
}

export async function putImage(env, device, id, variant, request) {
  const length = Number(request.headers.get('content-length'));
  // R2 requires a body stream with a known byte length.
  requireValue(request.body && integer(length) && length > 0, 'image_length_required', 411);
  const db = env.DB;
  const [, result] = await db.batch([
    db.prepare(`INSERT INTO image_upload (id, device_id, created_at) VALUES (?, ?, ?)
      ON CONFLICT (id) DO NOTHING`).bind(id, device, Date.now()),
    db.prepare(`SELECT ${variant} AS written FROM image_upload WHERE id = ? AND device_id = ? AND retired = 0`).bind(id, device),
  ]);
  requireValue(result.results[0], 'image_unavailable', 409);
  if (result.results[0].written) return json({ written: true });
  const key = id + '/' + variant;
  const { readable, writable } = new FixedLengthStream(length);
  await Promise.all([request.body.pipeTo(writable), env.IMAGES.put(key, readable)]);
  const written = await db.prepare(`UPDATE image_upload SET ${variant} = 1
    WHERE id = ? AND device_id = ? AND retired = 0`).bind(id, device).run();
  if (!written.meta.changes) {
    await env.IMAGES.delete(key);
    return json({ error: 'image_unavailable' }, 409);
  }
  return json({ written: true });
}

export async function getImage(env, id, variant) {
  const entry = await env.DB.prepare('SELECT 1 FROM clipboard WHERE object_id = ?').bind(id).first();
  requireValue(entry, 'not_found', 404);
  const object = await env.IMAGES.get(id + '/' + variant);
  requireValue(object, 'not_found', 404);
  return binary(object.body, object.size);
}

export async function cleanImages(env, oldest) {
  const retired = await env.DB.prepare(`UPDATE image_upload SET retired = 1
    WHERE retired = 1 OR (created_at < ? AND NOT EXISTS (
      SELECT 1 FROM clipboard WHERE object_id = image_upload.id
    )) RETURNING id`).bind(oldest).all();
  const ids = retired.results.map(row => row.id);
  if (!ids.length) return;
  // R2 bulk deletion accepts at most 1,000 keys. Each upload owns two keys.
  for (let cursor = 0; cursor < ids.length; cursor += 500) {
    const group = ids.slice(cursor, cursor + 500);
    await env.IMAGES.delete(group.flatMap(id => [id + '/original', id + '/thumbnail']));
    await env.DB.batch(group.map(id => env.DB.prepare('DELETE FROM image_upload WHERE id = ? AND retired = 1').bind(id)));
  }
}
