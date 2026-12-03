//! The append-only, hash-chained audit log.
//!
//! Each event's hash is SHA-256 over its sequence number, time, action, detail JSON and the
//! previous event's hash, so changing, removing or reordering any event breaks every hash after it.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::hash::sha256_bytes;
use crate::model::Sha256Hex;
use crate::timefmt::{fmt_ts, parse_ts};

/// `prev_hash` of the first event.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// One audit log entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// 1, 2, 3, ... with no gaps.
    pub seq: i64,
    pub at_utc: DateTime<Utc>,
    /// Short verb, e.g. `vault_created`, `extraction_imported`, `tag_added`.
    pub action: String,
    /// Event details as compact JSON.
    pub detail_json: String,
    pub prev_hash: Sha256Hex,
    pub hash: Sha256Hex,
}

/// Result of walking the chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainCheck {
    pub entries: u64,
    pub ok: bool,
    /// The first sequence number whose link or hash does not check out.
    pub first_bad_seq: Option<i64>,
}

/// The bytes an event's hash covers.
fn event_hash(
    seq: i64,
    at_utc: &str,
    action: &str,
    detail_json: &str,
    prev_hash: &str,
) -> Sha256Hex {
    let canonical =
        format!("ievault-audit-v1\n{seq}\n{at_utc}\n{action}\n{detail_json}\n{prev_hash}");
    sha256_bytes(canonical.as_bytes())
}

/// Appends one event. Call inside the same transaction as the write it describes.
pub(crate) fn append(
    conn: &Connection,
    action: &str,
    detail: &serde_json::Value,
) -> Result<AuditEvent> {
    let last: Option<(i64, String)> = conn
        .query_row(
            "SELECT seq, hash FROM audit_log ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (seq, prev_hash) = match last {
        Some((seq, hash)) => (seq + 1, hash),
        None => (1, GENESIS_HASH.to_string()),
    };
    let at = Utc::now();
    let at_text = fmt_ts(&at);
    let detail_json = serde_json::to_string(detail)?;
    let hash = event_hash(seq, &at_text, action, &detail_json, &prev_hash);
    conn.execute(
        "INSERT INTO audit_log (seq, at_utc, action, detail_json, prev_hash, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![seq, at_text, action, detail_json, prev_hash, hash.0],
    )?;
    Ok(AuditEvent {
        seq,
        at_utc: at,
        action: action.to_string(),
        detail_json,
        prev_hash: Sha256Hex(prev_hash),
        hash,
    })
}

/// Every event, oldest first.
pub(crate) fn all(conn: &Connection) -> Result<Vec<AuditEvent>> {
    let mut stmt = conn.prepare(
        "SELECT seq, at_utc, action, detail_json, prev_hash, hash FROM audit_log ORDER BY seq",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (seq, at, action, detail_json, prev_hash, hash) = row?;
        out.push(AuditEvent {
            seq,
            at_utc: parse_ts(&at)?,
            action,
            detail_json,
            prev_hash: Sha256Hex(prev_hash),
            hash: Sha256Hex(hash),
        });
    }
    Ok(out)
}

/// Walks the chain from the first event and reports the first broken link.
pub(crate) fn check(conn: &Connection) -> Result<ChainCheck> {
    let mut stmt = conn.prepare(
        "SELECT seq, at_utc, action, detail_json, prev_hash, hash FROM audit_log ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    let mut expected_seq = 1i64;
    let mut expected_prev = GENESIS_HASH.to_string();
    let mut entries = 0u64;
    let mut first_bad_seq = None;
    while let Some(r) = rows.next()? {
        entries += 1;
        let seq: i64 = r.get(0)?;
        let at: String = r.get(1)?;
        let action: String = r.get(2)?;
        let detail_json: String = r.get(3)?;
        let prev_hash: String = r.get(4)?;
        let hash: String = r.get(5)?;
        if first_bad_seq.is_none() {
            let recomputed = event_hash(seq, &at, &action, &detail_json, &prev_hash);
            if seq != expected_seq || prev_hash != expected_prev || recomputed.0 != hash {
                first_bad_seq = Some(seq);
            }
        }
        expected_seq = seq + 1;
        expected_prev = hash;
    }
    if entries == 0 {
        // A vault always has at least its creation event, so an empty log was emptied.
        first_bad_seq = Some(1);
    }
    Ok(ChainCheck {
        entries,
        ok: first_bad_seq.is_none(),
        first_bad_seq,
    })
}
