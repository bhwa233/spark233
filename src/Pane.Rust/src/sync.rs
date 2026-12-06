use crate::{
    clipboard,
    platform::{credentials, http},
    storage,
    sync_crypto::ContentKey,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io, path::Path};
use url::Url;
use uuid::Uuid;

pub const DEFAULT_SITE: &str = "https://own.bhwa233.com";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredCredentials {
    pub site_url: String,
    pub server_url: String,
    pub space: String,
    pub device_id: String,
    pub device_name: String,
    pub token: String,
    pub key_id: String,
    pub content_key_b64: String,
}

impl StoredCredentials {
    pub fn content_key(&self) -> clipboard::Result<ContentKey> {
        let bytes: [u8; 32] = STANDARD
            .decode(&self.content_key_b64)?
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid stored sync key"))?;
        Ok(ContentKey {
            space: self.space.clone(),
            key_id: Uuid::parse_str(&self.key_id)?,
            bytes,
        })
    }

    pub fn read(data: &Path) -> clipboard::Result<Option<Self>> {
        let path = data.join("sync-credentials.bin");
        match fs::read(&path) {
            Ok(enc) => {
                let plain = credentials::unprotect(&enc)?;
                Ok(Some(serde_json::from_slice(&plain)?))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, data: &Path) -> clipboard::Result<()> {
        fs::create_dir_all(data)?;
        let plain = serde_json::to_vec(self)?;
        let enc = credentials::protect(&plain)?;
        storage::write_atomic(&data.join("sync-credentials.bin"), &enc)?;
        Ok(())
    }

    pub fn clear(data: &Path) -> io::Result<()> {
        match fs::remove_file(data.join("sync-credentials.bin")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutboxOp {
    pub op_id: String,
    pub kind: String,
    pub entity: String,
    pub field: String,
    pub base_version: i64,
    pub payload_json: Option<String>,
    pub deleted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipboardOutboxOp {
    pub op_id: String,
    pub entry_id: String,
    pub copied_at: i64,
    pub is_move: bool,
    pub payload_json: Option<String>,
    pub object_id: Option<String>,
    pub image_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteRecord {
    pub kind: String,
    pub entity: String,
    pub field: String,
    pub cipher: Option<String>,
    pub version: i64,
    pub base: i64,
    #[serde(rename = "operationId")]
    pub operation_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub pushed_records: usize,
    pub pushed_clipboard: usize,
    pub pulled_records: usize,
    pub conflicts: usize,
    pub cursor: i64,
}

pub struct SyncStore {
    db: Connection,
}

impl SyncStore {
    pub fn open(data: &Path) -> clipboard::Result<Self> {
        fs::create_dir_all(data)?;
        let db = Connection::open(data.join("sync.sqlite3"))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS sync_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_records (
                kind TEXT NOT NULL,
                entity TEXT NOT NULL,
                field TEXT NOT NULL,
                payload_json TEXT,
                version INTEGER NOT NULL DEFAULT 0,
                deleted INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (kind, entity, field)
            );
            CREATE TABLE IF NOT EXISTS sync_outbox (
                op_id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                entity TEXT NOT NULL,
                field TEXT NOT NULL,
                base_version INTEGER NOT NULL,
                payload_json TEXT,
                deleted INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_clipboard_outbox (
                op_id TEXT PRIMARY KEY,
                entry_id TEXT NOT NULL,
                copied_at INTEGER NOT NULL,
                is_move INTEGER NOT NULL DEFAULT 0,
                payload_json TEXT,
                object_id TEXT,
                image_path TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sync_conflicts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                entity TEXT NOT NULL,
                field TEXT NOT NULL,
                local_json TEXT,
                remote_json TEXT,
                created_at INTEGER NOT NULL
            );",
        )?;
        if !db.column_exists(None, "sync_clipboard_outbox", "image_path")? {
            db.execute(
                "ALTER TABLE sync_clipboard_outbox ADD COLUMN image_path TEXT",
                [],
            )?;
        }
        Ok(Self { db })
    }

    pub fn cursor(&self) -> clipboard::Result<i64> {
        let value: Option<String> = self
            .db
            .query_row("SELECT value FROM sync_meta WHERE key='cursor'", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(value.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0))
    }

    /// Commits a local record mutation and its pending upload operation in ONE SQLite transaction.
    pub fn enqueue_record(
        &mut self,
        kind: &str,
        entity: &str,
        field: &str,
        payload_json: Option<&str>,
        deleted: bool,
    ) -> clipboard::Result<String> {
        let now = chrono::Utc::now().timestamp_millis();
        let op_id = Uuid::new_v4().to_string();
        let tx = self.db.transaction()?;
        let base_version: i64 = tx
            .query_row(
                "SELECT version FROM sync_records WHERE kind=?1 AND entity=?2 AND field=?3",
                params![kind, entity, field],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        tx.execute(
            "INSERT INTO sync_records (kind, entity, field, payload_json, version, deleted, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(kind, entity, field) DO UPDATE SET
               payload_json = excluded.payload_json,
               deleted = excluded.deleted,
               updated_at = excluded.updated_at",
            params![kind, entity, field, payload_json, base_version, i32::from(deleted), now],
        )?;
        // Replace any superseded uncommitted local op for the same slot while preserving base_version.
        let existing_base: Option<i64> = tx
            .query_row(
                "SELECT base_version FROM sync_outbox WHERE kind=?1 AND entity=?2 AND field=?3 LIMIT 1",
                params![kind, entity, field],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "DELETE FROM sync_outbox WHERE kind=?1 AND entity=?2 AND field=?3",
            params![kind, entity, field],
        )?;
        tx.execute(
            "INSERT INTO sync_outbox (op_id, kind, entity, field, base_version, payload_json, deleted, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                op_id,
                kind,
                entity,
                field,
                existing_base.unwrap_or(base_version),
                payload_json,
                i32::from(deleted),
                now
            ],
        )?;
        tx.commit()?;
        Ok(op_id)
    }

    pub fn enqueue_clipboard(
        &mut self,
        entry_id: &str,
        copied_at: i64,
        is_move: bool,
        payload_json: Option<&str>,
        object_id: Option<&str>,
        image_path: Option<&str>,
    ) -> clipboard::Result<String> {
        let op_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        self.db.execute(
            "INSERT INTO sync_clipboard_outbox (op_id, entry_id, copied_at, is_move, payload_json, object_id, image_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                op_id,
                entry_id,
                copied_at,
                i32::from(is_move),
                payload_json,
                object_id,
                image_path,
                now
            ],
        )?;
        Ok(op_id)
    }

    pub fn pending_records(&self) -> clipboard::Result<Vec<OutboxOp>> {
        let mut stmt = self.db.prepare(
            "SELECT op_id, kind, entity, field, base_version, payload_json, deleted
             FROM sync_outbox ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(OutboxOp {
                    op_id: r.get(0)?,
                    kind: r.get(1)?,
                    entity: r.get(2)?,
                    field: r.get(3)?,
                    base_version: r.get(4)?,
                    payload_json: r.get(5)?,
                    deleted: r.get::<_, i32>(6)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn pending_clipboard(&self) -> clipboard::Result<Vec<ClipboardOutboxOp>> {
        let mut stmt = self.db.prepare(
            "SELECT op_id, entry_id, copied_at, is_move, payload_json, object_id, image_path
             FROM sync_clipboard_outbox ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ClipboardOutboxOp {
                    op_id: r.get(0)?,
                    entry_id: r.get(1)?,
                    copied_at: r.get(2)?,
                    is_move: r.get::<_, i32>(3)? != 0,
                    payload_json: r.get(4)?,
                    object_id: r.get(5)?,
                    image_path: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn mark_record_committed(
        &mut self,
        op: &OutboxOp,
        server_version: i64,
    ) -> clipboard::Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM sync_outbox WHERE op_id=?1", params![op.op_id])?;
        tx.execute(
            "UPDATE sync_records SET version=?1 WHERE kind=?2 AND entity=?3 AND field=?4",
            params![server_version, op.kind, op.entity, op.field],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn record_conflict(&mut self, op: &OutboxOp) -> clipboard::Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO sync_conflicts (kind, entity, field, local_json, remote_json, created_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
            params![op.kind, op.entity, op.field, op.payload_json, now],
        )?;
        tx.execute("DELETE FROM sync_outbox WHERE op_id=?1", params![op.op_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_clipboard_committed(&mut self, op_id: &str) -> clipboard::Result<()> {
        self.db.execute(
            "DELETE FROM sync_clipboard_outbox WHERE op_id=?1",
            params![op_id],
        )?;
        Ok(())
    }

    /// Applies decrypted remote records AND advances the sync cursor in ONE SQLite transaction.
    pub fn apply_remote_batch(
        &mut self,
        decrypted: &[(String, String, String, Option<String>, i64)],
        next_cursor: i64,
    ) -> clipboard::Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let tx = self.db.transaction()?;
        for (kind, entity, field, payload, version) in decrypted {
            let deleted = payload.is_none();
            tx.execute(
                "INSERT INTO sync_records (kind, entity, field, payload_json, version, deleted, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(kind, entity, field) DO UPDATE SET
                   payload_json = excluded.payload_json,
                   version = excluded.version,
                   deleted = excluded.deleted,
                   updated_at = excluded.updated_at",
                params![kind, entity, field, payload, version, i32::from(deleted), now],
            )?;
        }
        tx.execute(
            "INSERT INTO sync_meta (key, value) VALUES ('cursor', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![next_cursor.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn read_record(
        &self,
        kind: &str,
        entity: &str,
        field: &str,
    ) -> clipboard::Result<Option<(Option<String>, i64, bool)>> {
        Ok(self
            .db
            .query_row(
                "SELECT payload_json, version, deleted FROM sync_records WHERE kind=?1 AND entity=?2 AND field=?3",
                params![kind, entity, field],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i32>(2)? != 0)),
            )
            .optional()?)
    }

    pub(crate) fn read_plugin_setting(&self, field: &str) -> clipboard::Result<Option<String>> {
        Ok(self.db.query_row(
            "SELECT payload_json FROM sync_outbox WHERE kind='setting' AND entity=?1 AND field=?2
             UNION ALL
             SELECT payload_json FROM sync_records WHERE kind='setting' AND entity=?1 AND field=?2
             LIMIT 1",
            params![crate::plugins::SYNC_ENTITY, field],
            |row| row.get(0),
        ).optional()?.flatten())
    }

    pub(crate) fn restore_plugin_settings(
        &mut self,
        settings: BTreeMap<String, Value>,
    ) -> clipboard::Result<()> {
        let tx = self.db.transaction()?;
        let now = chrono::Utc::now().timestamp_millis();
        for (field, value) in settings {
            let payload = serde_json::to_string(&value)?;
            tx.execute(
                "DELETE FROM sync_outbox WHERE kind='setting' AND entity=?1 AND field=?2",
                params![crate::plugins::SYNC_ENTITY, field],
            )?;
            tx.execute(
                "INSERT INTO sync_records (kind, entity, field, payload_json, deleted, updated_at)
                 VALUES ('setting', ?1, ?2, ?3, 0, ?4)
                 ON CONFLICT(kind, entity, field) DO UPDATE SET
                   payload_json=excluded.payload_json, deleted=0, updated_at=excluded.updated_at",
                params![crate::plugins::SYNC_ENTITY, field, payload, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn conflict_count(&self) -> clipboard::Result<i64> {
        Ok(self
            .db
            .query_row("SELECT COUNT(*) FROM sync_conflicts", [], |r| r.get(0))?)
    }
}

fn sync_address(value: &str) -> clipboard::Result<String> {
    let mut url = Url::parse(value.trim())?;
    let loopback = match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(host)) => host.is_loopback(),
        Some(url::Host::Ipv6(host)) => host.is_loopback(),
        None => false,
    };
    // Pairing codes, content keys and device tokens require TLS outside local testing.
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(io::Error::other("Use an HTTPS sync address or a local HTTP address").into());
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub async fn pair_device(
    data: &Path,
    site: &str,
    code: &str,
    device_name: &str,
) -> clipboard::Result<StoredCredentials> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RedeemedDevice {
        endpoint: String,
        space: String,
        id: Uuid,
        token: String,
        key_id: Uuid,
        key: String,
    }

    let site_url = sync_address(site)?;
    let code = code.trim();
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(io::Error::other("Pairing code must contain six digits").into());
    }
    let device_name = device_name.trim();
    let redeem_url = Url::parse(&format!("{site_url}/api/pane/redeem"))?;
    let mut redeem = http::request(
        &redeem_url,
        "POST",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "code": code,
            "name": device_name,
        }))?,
        None,
    )
    .await?;
    let redeem_bytes = redeem.read_all().await?;
    if !(200..300).contains(&redeem.status) {
        let response = serde_json::from_slice::<Value>(&redeem_bytes).ok();
        let error = response.as_ref().and_then(|body| body["error"].as_str());
        return Err(io::Error::other(match error {
            Some(error) => format!("Pairing failed (HTTP {}): {error}", redeem.status),
            None => format!("Pairing failed (HTTP {})", redeem.status),
        })
        .into());
    }
    let redeemed: RedeemedDevice = serde_json::from_slice(&redeem_bytes)?;
    let creds = StoredCredentials {
        site_url,
        server_url: sync_address(&redeemed.endpoint)?,
        space: redeemed.space,
        device_id: redeemed.id.to_string(),
        device_name: device_name.to_owned(),
        token: redeemed.token,
        key_id: redeemed.key_id.to_string(),
        content_key_b64: redeemed.key,
    };
    creds.content_key()?;
    creds.save(data)?;
    Ok(creds)
}

pub async fn revoke_current_device(
    data: &Path,
    creds: &StoredCredentials,
) -> clipboard::Result<Option<String>> {
    let url = Url::parse(&format!(
        "{}/v1/device",
        creds.server_url.trim_end_matches('/')
    ))?;
    let auth = format!("Bearer {}", creds.token);
    let response = http::request(
        &url,
        "DELETE",
        &[("Authorization", &auth)],
        Vec::new(),
        None,
    )
    .await;
    let remote_error = match response {
        Ok(response) if (200..300).contains(&response.status) => None,
        Ok(response) => Some(format!("HTTP {}", response.status)),
        Err(error) => Some(error.to_string()),
    };
    StoredCredentials::clear(data)?;
    Ok(remote_error)
}

pub async fn sync_once(data: &Path, creds: &StoredCredentials) -> clipboard::Result<SyncReport> {
    let mut store = SyncStore::open(data)?;
    let key = creds.content_key()?;
    let base = creds.server_url.trim_end_matches('/');
    let auth = format!("Bearer {}", creds.token);
    let mut report = SyncReport::default();

    // 1. Push pending record operations with stable op_id for idempotent retry.
    let pending = store.pending_records()?;
    let plugin_fields = if pending
        .iter()
        .any(|op| op.kind == "setting" && op.entity == crate::plugins::SYNC_ENTITY)
    {
        crate::plugins::list(data)?
            .iter()
            .filter(|plugin| plugin.enabled())
            .flat_map(crate::plugins::Plugin::sync_fields)
            .collect::<std::collections::HashSet<_>>()
    } else {
        std::collections::HashSet::new()
    };
    for op in pending {
        if op.kind == "setting"
            && op.entity == crate::plugins::SYNC_ENTITY
            && !plugin_fields.contains(&op.field)
        {
            continue;
        }
        let cipher = if op.deleted {
            None
        } else {
            let bytes = op.payload_json.as_deref().unwrap_or("").as_bytes();
            let env = key.encrypt(bytes, &op.kind, &op.entity, &op.field)?;
            Some(STANDARD.encode(env))
        };
        let url = Url::parse(&format!("{base}/v1/records"))?;
        let body = serde_json::to_vec(&json!({
            "kind": op.kind,
            "entity": op.entity,
            "field": op.field,
            "id": op.op_id,
            "base": op.base_version,
            "cipher": cipher,
            "delete": op.deleted,
        }))?;
        let mut resp = http::request(
            &url,
            "POST",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            body,
            None,
        )
        .await?;
        let raw = resp.read_all().await?;
        if (200..300).contains(&resp.status) {
            let parsed: Value = serde_json::from_slice(&raw)?;
            let version = parsed["version"].as_i64().unwrap_or(op.base_version + 1);
            store.mark_record_committed(&op, version)?;
            report.pushed_records += 1;
        } else if resp.status == 409 {
            store.record_conflict(&op)?;
            report.conflicts += 1;
        } else {
            return Err(
                io::Error::other(format!("Record upload failed (HTTP {})", resp.status)).into(),
            );
        }
    }

    // 2. Push pending clipboard entries (uploading encrypted R2 original + thumbnail first if image).
    for op in store.pending_clipboard()? {
        if !op.is_move
            && let (Some(object_id), Some(img_path)) = (&op.object_id, &op.image_path)
            && Path::new(img_path).is_file()
        {
            let original = fs::read(img_path)?;
            let thumb = build_thumbnail_png(&original).unwrap_or_else(|_| original.clone());
            for (variant, plain_bytes) in [("original", original), ("thumbnail", thumb)] {
                let cipher_bytes = key.encrypt(&plain_bytes, "image", object_id, variant)?;
                let img_url = Url::parse(&format!("{base}/v1/images/{object_id}/{variant}"))?;
                let len_hdr = cipher_bytes.len().to_string();
                let mut put_resp = http::request(
                    &img_url,
                    "PUT",
                    &[
                        ("Authorization", &auth),
                        ("Content-Type", "application/octet-stream"),
                        ("Content-Length", &len_hdr),
                    ],
                    cipher_bytes,
                    None,
                )
                .await?;
                let _ = put_resp.read_all().await?;
                if !(200..300).contains(&put_resp.status) {
                    return Err(io::Error::other(format!(
                        "Clipboard image {variant} upload failed (HTTP {})",
                        put_resp.status
                    ))
                    .into());
                }
            }
        }
        let cipher = if op.is_move {
            None
        } else {
            let bytes = op.payload_json.as_deref().unwrap_or("").as_bytes();
            let env = key.encrypt(bytes, "clipboard", &op.entry_id, "entry")?;
            Some(STANDARD.encode(env))
        };
        let url = Url::parse(&format!("{base}/v1/clipboard"))?;
        let body = serde_json::to_vec(&json!({
            "id": op.op_id,
            "entry": op.entry_id,
            "copiedAt": op.copied_at,
            "move": op.is_move,
            "cipher": cipher,
            "objectId": op.object_id,
        }))?;
        let mut resp = http::request(
            &url,
            "POST",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            body,
            None,
        )
        .await?;
        let _ = resp.read_all().await?;
        if (200..300).contains(&resp.status) || resp.status == 409 {
            store.mark_clipboard_committed(&op.op_id)?;
            if (200..300).contains(&resp.status) {
                report.pushed_clipboard += 1;
            }
        } else {
            return Err(io::Error::other(format!(
                "Clipboard upload failed (HTTP {})",
                resp.status
            ))
            .into());
        }
    }

    // 3. Pull incremental remote records (falling back to snapshot=1 on HTTP 409 snapshot_required).
    let mut cursor = store.cursor()?;
    let mut snapshot = false;
    loop {
        let url = if snapshot {
            Url::parse(&format!("{base}/v1/records?after={cursor}&snapshot=1"))?
        } else {
            Url::parse(&format!("{base}/v1/records?after={cursor}"))?
        };
        let mut resp =
            http::request(&url, "GET", &[("Authorization", &auth)], Vec::new(), None).await?;
        let raw = resp.read_all().await?;
        if resp.status == 409 && !snapshot {
            snapshot = true;
            cursor = 0;
            continue;
        }
        if !(200..300).contains(&resp.status) {
            return Err(
                io::Error::other(format!("Record pull failed (HTTP {})", resp.status)).into(),
            );
        }
        let page: Value = serde_json::from_slice(&raw)?;
        let records: Vec<RemoteRecord> = serde_json::from_value(page["records"].clone())?;
        let next = page["next"].as_i64().unwrap_or(cursor);
        let more = page["more"].as_bool().unwrap_or(false);
        let mut decrypted = Vec::with_capacity(records.len());
        for rec in &records {
            let plain = match &rec.cipher {
                Some(b64) => {
                    let bytes = STANDARD.decode(b64)?;
                    let dec = key.decrypt(&bytes, &rec.kind, &rec.entity, &rec.field)?;
                    Some(String::from_utf8(dec)?)
                }
                None => None,
            };
            decrypted.push((
                rec.kind.clone(),
                rec.entity.clone(),
                rec.field.clone(),
                plain,
                rec.version,
            ));
        }
        report.pulled_records += decrypted.len();
        store.apply_remote_batch(&decrypted, next)?;
        let note_updates: Vec<_> = decrypted
            .iter()
            .filter(|(kind, _, _, _, _)| kind == "note")
            .collect();
        if !note_updates.is_empty()
            && let Ok(mut notes_db) = crate::notes::open(&data.join("notes.sqlite3"))
        {
            for (_, entity, field, plain, _) in note_updates {
                let _ =
                    crate::notes::apply_sync_record(&mut notes_db, entity, field, plain.as_deref());
            }
        }
        cursor = next;
        if !more {
            break;
        }
    }
    report.cursor = cursor;
    Ok(report)
}

fn build_thumbnail_png(bytes: &[u8]) -> clipboard::Result<Vec<u8>> {
    let img = image::load_from_memory(bytes)?;
    let thumb = img.thumbnail(320, 320);
    let mut out = Vec::new();
    let mut cursor = io::Cursor::new(&mut out);
    thumb.write_to(&mut cursor, image::ImageFormat::Png)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_outbox_commits_and_recovers_cursor_and_conflicts_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SyncStore::open(dir.path()).unwrap();
        assert_eq!(store.cursor().unwrap(), 0);

        let op1 = store
            .enqueue_record(
                "note",
                "11111111-1111-1111-1111-111111111111",
                "content",
                Some("{\"body\":\"v1\"}"),
                false,
            )
            .unwrap();
        let pending = store.pending_records().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].op_id, op1);

        // Simulate disconnect before ack: reopening still has the exact same op_id for idempotent replay.
        drop(store);
        let mut store = SyncStore::open(dir.path()).unwrap();
        let pending = store.pending_records().unwrap();
        assert_eq!(pending[0].op_id, op1);

        store.mark_record_committed(&pending[0], 5).unwrap();
        assert!(store.pending_records().unwrap().is_empty());

        // Apply remote batch + cursor advance atomically.
        store
            .apply_remote_batch(
                &[(
                    "note".to_owned(),
                    "11111111-1111-1111-1111-111111111111".to_owned(),
                    "content".to_owned(),
                    Some("{\"body\":\"remote\"}".to_owned()),
                    6,
                )],
                6,
            )
            .unwrap();
        assert_eq!(store.cursor().unwrap(), 6);
        let rec = store
            .read_record("note", "11111111-1111-1111-1111-111111111111", "content")
            .unwrap()
            .unwrap();
        assert_eq!(rec.1, 6);
        assert!(!rec.2);

        // Conflict copy creation.
        let _ = store
            .enqueue_record(
                "note",
                "11111111-1111-1111-1111-111111111111",
                "content",
                Some("{\"body\":\"conflict\"}"),
                false,
            )
            .unwrap();
        let op = store.pending_records().unwrap().remove(0);
        store.record_conflict(&op).unwrap();
        assert_eq!(store.conflict_count().unwrap(), 1);
    }

    #[test]
    fn loopback_sync_pairs_pushes_pulls_and_revokes_end_to_end() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let key = ContentKey::generate("pane").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("fixture.exe"), b"fixture").unwrap();
        fs::write(
            source.path().join("manifest.json"),
            serde_json::to_vec(&json!({
                "id":"fixture-42", "name":"Settings fixture", "version":"1.0.0",
                "host":">=0.1.0", "entry":"fixture.exe", "runtime":"stdio",
                "extensions":{}, "permissions":["config.read","config.write","sync.settings"],
                "syncSettings":["view-mode"]
            }))
            .unwrap(),
        )
        .unwrap();
        crate::plugins::install(dir.path(), source.path()).unwrap();
        let plugin = crate::plugins::list(dir.path()).unwrap().remove(0);
        crate::plugins::enable(&plugin, true).unwrap();
        let plugin = crate::plugins::list(dir.path()).unwrap().remove(0);
        let plugin_field = plugin.sync_fields().next().unwrap();
        plugin
            .config(dir.path(), "privateToken", Some(&json!("local-fixture")))
            .unwrap();
        plugin
            .config(dir.path(), "view-mode", Some(&json!("compact")))
            .unwrap();
        plugin
            .config(dir.path(), "view-mode", Some(&json!("local-mode")))
            .unwrap();
        let source_manifest = source.path().join("manifest.json");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&source_manifest).unwrap()).unwrap();
        manifest["id"] = json!("disabled-fixture");
        fs::write(&source_manifest, serde_json::to_vec(&manifest).unwrap()).unwrap();
        crate::plugins::install(dir.path(), source.path()).unwrap();
        let disabled = crate::plugins::list(dir.path())
            .unwrap()
            .into_iter()
            .find(|plugin| plugin.manifest.id == "disabled-fixture")
            .unwrap();
        crate::plugins::enable(&disabled, true).unwrap();
        disabled
            .config(dir.path(), "view-mode", Some(&json!("hold-offline")))
            .unwrap();
        crate::plugins::enable(&disabled, false).unwrap();
        let remote_plugin_cipher = STANDARD.encode(
            key.encrypt(
                b"\"peer-mode\"",
                "setting",
                crate::plugins::SYNC_ENTITY,
                &plugin_field,
            )
            .unwrap(),
        );
        let pairing_key = STANDARD.encode(key.bytes);
        let key_id = key.key_id;
        let remote_note_id = "22222222-2222-2222-2222-222222222222";
        let remote_cipher = STANDARD.encode(
            key.encrypt(
                b"{\"body\":\"from-peer\"}",
                "note",
                remote_note_id,
                "content",
            )
            .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_clone = seen_paths.clone();

        let server = std::thread::spawn(move || {
            let mut interrupted_id = None;
            for request in 0..9 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = Vec::new();
                let content_offset = loop {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    req.extend_from_slice(&buf[..n]);
                    if let Some(offset) = req.windows(4).position(|part| part == b"\r\n\r\n") {
                        break offset + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&req[..content_offset]);
                let first = headers.lines().next().unwrap_or("");
                let mut start = first.split_whitespace();
                let method = start.next().unwrap_or("").to_owned();
                let path = start.next().unwrap_or("").to_owned();
                let content_length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find_map(|(header, value)| {
                        header
                            .eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if req.len() < content_offset + content_length {
                    let mut remaining = vec![0u8; content_offset + content_length - req.len()];
                    stream.read_exact(&mut remaining).unwrap();
                    req.extend_from_slice(&remaining);
                }
                seen_clone.lock().unwrap().push(format!("{method} {path}"));

                let (status, body) = match (method.as_str(), path.as_str()) {
                    ("POST", "/api/pane/redeem") => (
                        200,
                        json!({
                            "id": "33333333-3333-3333-3333-333333333333",
                            "token": "a".repeat(43),
                            "endpoint": format!("http://{addr}"),
                            "space": "pane",
                            "keyId": key_id,
                            "key": pairing_key,
                        })
                        .to_string(),
                    ),
                    ("POST", "/v1/records") => {
                        let payload: Value =
                            serde_json::from_slice(&req[content_offset..]).unwrap();
                        if request == 1 {
                            // Accept the first operation, then lose its receipt on the wire.
                            interrupted_id = Some(payload["id"].clone());
                            stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{",
                            ).unwrap();
                            continue;
                        }
                        if request == 2 {
                            assert_eq!(interrupted_id.as_ref(), Some(&payload["id"]));
                        }
                        let entity = payload["entity"].as_str().unwrap();
                        let field = payload["field"].as_str().unwrap();
                        if entity == crate::plugins::SYNC_ENTITY {
                            assert_eq!(field, plugin_field);
                            assert!(field.bytes().all(|byte| byte.is_ascii_alphabetic()));
                            let cipher = STANDARD
                                .decode(payload["cipher"].as_str().unwrap())
                                .unwrap();
                            let plain = key.decrypt(&cipher, "setting", entity, field).unwrap();
                            assert_eq!(plain, b"\"local-mode\"");
                        } else {
                            assert_eq!(entity, "host");
                        }
                        (200, json!({ "version": 1 }).to_string())
                    }
                    ("PUT", p) if p.starts_with("/v1/images/") => {
                        (200, json!({ "written": true }).to_string())
                    }
                    ("POST", "/v1/clipboard") => (
                        200,
                        json!({ "entry": "44444444-4444-4444-4444-444444444444" }).to_string(),
                    ),
                    ("GET", p) if p.starts_with("/v1/records") => (
                        200,
                        json!({
                            "records": [{
                                "kind": "note",
                                "entity": remote_note_id,
                                "field": "content",
                                "cipher": remote_cipher,
                                "version": 2,
                                "base": 0,
                                "operationId": "55555555-5555-5555-5555-555555555555"
                            }, {
                                "kind": "setting",
                                "entity": crate::plugins::SYNC_ENTITY,
                                "field": plugin_field,
                                "cipher": remote_plugin_cipher,
                                "version": 3,
                                "base": 1,
                                "operationId": "77777777-7777-7777-7777-777777777777"
                            }],
                            "next": 3,
                            "through": 3,
                            "more": false
                        })
                        .to_string(),
                    ),
                    ("DELETE", "/v1/device") => (200, json!({ "revoked": true }).to_string()),
                    _ => (404, json!({ "error": "not_found" }).to_string()),
                };
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let img_path = dir.path().join("sample.png");
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        img.save(&img_path).unwrap();
        let base = format!("http://{addr}");
        futures_lite::future::block_on(async {
            let creds = pair_device(dir.path(), &base, "123456", "TestPC")
                .await
                .unwrap();
            let mut store = SyncStore::open(dir.path()).unwrap();
            store
                .enqueue_record(
                    "setting",
                    "host",
                    "general",
                    Some("{\"theme\":\"dark\"}"),
                    false,
                )
                .unwrap();
            store
                .enqueue_clipboard(
                    "44444444-4444-4444-4444-444444444444",
                    1000,
                    false,
                    Some("{\"kind\":\"image\"}"),
                    Some("66666666-6666-6666-6666-666666666666"),
                    Some(img_path.to_str().unwrap()),
                )
                .unwrap();
            drop(store);

            assert!(sync_once(dir.path(), &creds).await.is_err());
            assert_eq!(SyncStore::open(dir.path()).unwrap().cursor().unwrap(), 0);
            let report = sync_once(dir.path(), &creds).await.unwrap();
            assert_eq!(report.pushed_records, 2);
            assert_eq!(report.pushed_clipboard, 1);
            assert_eq!(report.pulled_records, 2);
            assert_eq!(report.cursor, 3);
            assert_eq!(
                plugin.config(dir.path(), "view-mode", None).unwrap(),
                "peer-mode"
            );
            assert_eq!(
                plugin.config(dir.path(), "privateToken", None).unwrap(),
                "local-fixture"
            );

            let notes_db = crate::notes::open(&dir.path().join("notes.sqlite3")).unwrap();
            let notes = crate::notes::list(&notes_db, false).unwrap();
            assert_eq!(notes.len(), 1);
            assert_eq!(notes[0].draft.body, "from-peer");

            assert!(
                revoke_current_device(dir.path(), &creds)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(StoredCredentials::read(dir.path()).unwrap().is_none());
        });
        server.join().unwrap();
        let seen = seen_paths.lock().unwrap();
        assert_eq!(seen.len(), 9);
        assert!(
            seen.iter()
                .any(|p| p == "PUT /v1/images/66666666-6666-6666-6666-666666666666/original")
        );
        assert!(
            seen.iter()
                .any(|p| p == "PUT /v1/images/66666666-6666-6666-6666-666666666666/thumbnail")
        );
    }
}
