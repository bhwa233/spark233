import { decode, encode, integer, json, pageSize, requireValue, uuid } from './protocol.mjs';

const fields = new Set(['content', 'category', 'tags', 'recycled']);

export async function writeRecord(db, input) {
  const { kind, entity, field, id, base, cipher } = input;
  const deleted = input.delete === true || cipher === null;
  requireValue(uuid.test(id) && integer(base));
  requireValue(
    (kind === 'setting' && /^[a-zA-Z]+$/.test(entity) && /^[a-zA-Z]+$/.test(field) && !deleted) ||
    (kind === 'note' && uuid.test(entity) && fields.has(field) && (!deleted || field === 'content')),
  );
  const bytes = deleted ? new ArrayBuffer(0) : decode(cipher).buffer;
  // Eligibility and materialization are part of one D1 transaction.
  const [, receipt, current] = await db.batch([
    db.prepare(`INSERT INTO change_log (operation_id, kind, entity, field, cipher, base, created_at)
      SELECT ?1, ?2, ?3, ?4, CASE WHEN ?8 = 1 THEN NULL ELSE ?5 END, ?6, ?7
      WHERE ?2 = 'setting' OR (?4 = 'content' AND (
        (?6 = 0 AND ?8 = 0 AND NOT EXISTS (
          SELECT 1 FROM record WHERE kind = 'note' AND entity = ?3 AND field = 'content'
        )) OR EXISTS (
          SELECT 1 FROM record WHERE kind = 'note' AND entity = ?3 AND field = 'content' AND
            ((cipher IS NOT NULL AND version = ?6) OR (cipher IS NULL AND ?8 = 0 AND base = ?6))
        )
      )) OR (?4 <> 'content' AND EXISTS (
        SELECT 1 FROM record WHERE kind = 'note' AND entity = ?3 AND field = 'content' AND cipher IS NOT NULL
      ))
      ON CONFLICT (operation_id) DO NOTHING`)
      .bind(id, kind, entity, field, bytes, base, Date.now(), deleted ? 1 : 0),
    // Include an operation receipt even if a newer edit superseded its materialized record.
    db.prepare('SELECT version FROM change_log WHERE operation_id = ?').bind(id),
    db.prepare(`SELECT version, base, cipher IS NULL AS deleted FROM record
      WHERE kind = ? AND entity = ? AND field = 'content'`).bind(kind, entity),
  ]);
  if (receipt.results[0]) return json(receipt.results[0]);
  return json({ error: 'note_conflict', current: current.results[0] ?? null }, 409);
}

export async function readRecords(db, query, notesOnly = false) {
  const after = Number(query.get('after') ?? 0);
  const providedMark = query.get('through');
  const snapshot = notesOnly || query.get('snapshot') === '1';
  const through = providedMark === null ? null : Number(providedMark);
  requireValue(integer(after) && (through === null || (integer(through) && through >= after)));
  const table = snapshot ? 'record' : 'change_log';
  const [watermark, page] = await db.batch([
    db.prepare(`SELECT compacted_through AS compacted,
      max(compacted_through, coalesce((SELECT max(version) FROM change_log), 0)) AS latest
      FROM space`),
    db.prepare(`SELECT kind, entity, field, CASE WHEN cipher IS NOT NULL THEN hex(cipher) END AS cipher,
        version, base, operation_id AS operationId
      FROM ${table}
      WHERE version > ? AND (? IS NULL OR version <= ?)
        AND (${notesOnly ? "kind = 'note' AND EXISTS (SELECT 1 FROM record n WHERE n.kind = 'note' AND n.entity = record.entity AND n.field = 'content' AND n.cipher IS NOT NULL)" : '1'})
      ORDER BY version LIMIT ?`).bind(after, through, through, pageSize),
  ]);
  const bounds = watermark.results[0] ?? { latest: 0, compacted: 0 };
  if (!snapshot && after < bounds.compacted) return json({ error: 'snapshot_required' }, 409);
  const records = page.results.map(row => ({ ...row, cipher: encode(row.cipher) }));
  const mark = through ?? bounds.latest;
  const next = records.length === pageSize ? records.at(-1).version : mark;
  return json({ records, next, through: mark, more: next < mark });
}
