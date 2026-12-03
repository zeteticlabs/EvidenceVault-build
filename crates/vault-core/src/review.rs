//! The overnight case review's storage (docs/OVERNIGHT.md section 3).
//!
//! - Run bookkeeping (`review_runs`, `review_units`) says which units of work are finished, so
//!   a run that stopped (pause, crash, power loss) continues without redoing any of them. It is
//!   not evidence: only `review_started`, `review_paused`, `review_failed` and
//!   `review_finished` are audited, not every bookkeeping write.
//! - Derived data (`document_texts`, `review_answers`, `review_months`, `pattern_candidates`)
//!   is made on this computer from the case. Each row carries the SHA-256 of its own content;
//!   the tables together are digested as `review_digest`, kept apart from `raw_digest` and
//!   `transcript_digest`. [`Vault::save_unit`] writes one unit's derived rows, its unit row and
//!   one `review_saved` audit event in ONE transaction, and refuses (`VaultError::Corrupt`) when
//!   the tables no longer match their last recorded digest.
//! - Her decisions on pattern candidates (`pattern_decisions`) are an overlay like tags:
//!   audited, never digested as derived data. "Keep this" also adds the category's tag.
//!
//! Nothing here deletes a derived row: a fresh run adds a new run; months copy forward.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::audit;
use crate::error::{Result, VaultError};
use crate::model::Sha256Hex;
use crate::timefmt::{fmt_ts, parse_opt_ts, parse_ts};
use crate::vault::{Vault, last_recorded, review_digest, to_i64};

// ------------------------------------------------------------------ types

/// One overnight run (bookkeeping). `state` and `stage` are the desktop's
/// `RunState` / `OvernightStageId` names, stored as text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRun {
    pub id: String,
    pub state: String,
    pub stop_reason: Option<String>,
    pub started_utc: DateTime<Utc>,
    pub updated_utc: DateTime<Utc>,
    pub finished_utc: Option<DateTime<Utc>>,
    /// First time the finished review was opened.
    pub opened_utc: Option<DateTime<Utc>>,
    pub stage: String,
    /// What the run was asked to do (counts, model ids, time zone, late-night hours, estimate).
    pub plan_json: String,
    /// The assembled morning review (stage 6, or a partial one at a pause).
    pub review_json: Option<String>,
}

/// How a unit of work ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UnitState {
    Done,
    Failed,
    Skipped,
    /// A month copied from an earlier run without a model call.
    Copied,
}

impl UnitState {
    pub fn as_str(self) -> &'static str {
        match self {
            UnitState::Done => "Done",
            UnitState::Failed => "Failed",
            UnitState::Skipped => "Skipped",
            UnitState::Copied => "Copied",
        }
    }

    fn parse(s: &str) -> Result<UnitState> {
        Ok(match s {
            "Done" => UnitState::Done,
            "Failed" => UnitState::Failed,
            "Skipped" => UnitState::Skipped,
            "Copied" => UnitState::Copied,
            other => {
                return Err(VaultError::Corrupt(format!("unknown unit state {other:?}")));
            }
        })
    }
}

/// One finished unit of an overnight run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewUnit {
    /// `file:gemma4-e4b`, `doc:<id>`, `voice:<sha256>`, `q:<starter_id>`, `month:2024-03:2`,
    /// `assemble`.
    pub unit_key: String,
    pub stage: String,
    pub state: UnitState,
    /// Failure words for "Things to check".
    pub detail: Option<String>,
    /// How long it took.
    pub ms: u64,
    pub finished_utc: DateTime<Utc>,
}

/// A checked answer to one starter question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewAnswerRow {
    pub starter_id: String,
    /// Verified text with `[S#]` labels.
    pub text: String,
    /// `AnswerSource[]` as JSON.
    pub sources_json: String,
    pub removed_count: u64,
    pub items_considered: u64,
    pub safety: bool,
    pub model_id: String,
    pub created_utc: DateTime<Utc>,
}

/// One batch of one month's read-through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewMonthRow {
    /// `YYYY-MM` in the run's time zone.
    pub month: String,
    /// 1-based.
    pub batch: u32,
    /// Of the whole month (sorted message GUIDs plus transcript ids).
    pub fingerprint: String,
    /// `ReviewNote[]` (verified) as JSON.
    pub notes_json: String,
    pub message_count: u64,
    pub safety: bool,
    pub model_id: String,
    pub created_utc: DateTime<Utc>,
}

/// A pattern candidate the AI proposed and the app checked word for word.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternCandidateRow {
    pub message_guid: String,
    /// `PatternCategoryId` name.
    pub category: String,
    /// Word for word from the message.
    pub quote: String,
    pub first_run_id: String,
    pub model_id: String,
    pub created_utc: DateTime<Utc>,
    /// Her decision, if she made one: `Kept` or `NotRelevant`.
    pub decision: Option<String>,
    pub decided_utc: Option<DateTime<Utc>>,
}

/// Text read from a document picture (derived; the raw document row is never changed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentTextRow {
    pub document_id: String,
    /// `Ocr:<engine>`.
    pub method: String,
    pub text: String,
    pub created_utc: DateTime<Utc>,
}

/// A derived row to save with a unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewRow {
    DocumentText {
        document_id: String,
        method: String,
        text: String,
    },
    Answer(ReviewAnswerRow),
    Month(ReviewMonthRow),
    Candidate {
        message_guid: String,
        category: String,
        quote: String,
        model_id: String,
    },
}

/// One unit's results, written in one transaction by [`Vault::save_unit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitSave {
    pub unit_key: String,
    pub stage: String,
    pub state: UnitState,
    pub detail: Option<String>,
    pub ms: u64,
    pub rows: Vec<ReviewRow>,
}

/// A document without text whose bytes the vault holds and that is a picture or a PDF (a
/// scanned one, since it has no text layer), and whose text was not read yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentNeedingText {
    pub id: String,
    pub title: String,
    /// `image` or `pdf`.
    pub kind: String,
    pub mime_type: Option<String>,
    pub page_count: Option<u32>,
}

/// A message as the overnight review reads it (light: no edit history or tapbacks).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewMessage {
    pub guid: String,
    pub chat_guid: Option<String>,
    /// Handle key of the sender; `None` for her own messages.
    pub sender: Option<String>,
    pub from_me: bool,
    pub sent_utc: DateTime<Utc>,
    pub text: Option<String>,
    /// Machine transcripts of the audio this message carries: `(audio sha256, text)`.
    pub transcripts: Vec<(String, String)>,
}

/// An audio attachment the vault holds bytes for (any transcript state).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioNote {
    pub sha256: String,
    pub message_guid: String,
    pub file_name: Option<String>,
    pub size_bytes: Option<u64>,
    /// The newest transcript's length, when there is one.
    pub transcript_duration_ms: Option<u64>,
    pub transcript_incomplete: bool,
}

/// Her decision on a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateDecision {
    Kept,
    NotRelevant,
}

impl CandidateDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateDecision::Kept => "Kept",
            CandidateDecision::NotRelevant => "NotRelevant",
        }
    }
}

// ------------------------------------------------------------------ digests

/// SHA-256 of a row's content columns (every column but `content_sha256`, in table order).
fn row_digest(cells: &[Value]) -> Result<String> {
    let json: Vec<serde_json::Value> = cells
        .iter()
        .map(|v| match v {
            Value::Null => serde_json::Value::Null,
            Value::Integer(n) => json!(n),
            Value::Real(x) => json!(x),
            Value::Text(t) => json!(t),
            Value::Blob(b) => json!({ "blob": hex::encode(b) }),
        })
        .collect();
    let mut h = Sha256::new();
    h.update(serde_json::to_string(&json)?.as_bytes());
    Ok(hex::encode(h.finalize()))
}

/// The derived tables, their content columns (all but `content_sha256`) and key columns.
const DERIVED: [(&str, &str, &str); 4] = [
    (
        "document_texts",
        "document_id, method, text, created_utc",
        "document_id",
    ),
    (
        "review_answers",
        "run_id, starter_id, text, sources_json, removed_count, items_considered, safety, \
         model_id, created_utc",
        "run_id, starter_id",
    ),
    (
        "review_months",
        "run_id, month, batch, fingerprint, notes_json, message_count, safety, model_id, \
         created_utc",
        "run_id, month, batch",
    ),
    (
        "pattern_candidates",
        "message_guid, category, quote, first_run_id, model_id, created_utc",
        "message_guid, category",
    ),
];

/// Result of re-hashing every derived review row.
pub(crate) struct ReviewCheck {
    pub checked: u64,
    pub altered: Vec<String>,
}

pub(crate) fn check_review_rows(conn: &Connection) -> Result<ReviewCheck> {
    let mut out = ReviewCheck {
        checked: 0,
        altered: Vec::new(),
    };
    for (table, columns, key) in DERIVED {
        let n = columns.split(',').count();
        let keys = key.split(',').count();
        let mut stmt = conn.prepare(&format!(
            "SELECT {columns}, content_sha256, {key} FROM {table} ORDER BY {key}"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            out.checked += 1;
            let mut cells = Vec::with_capacity(n);
            for i in 0..n {
                cells.push(row.get::<_, Value>(i)?);
            }
            let recorded: String = row.get(n)?;
            if row_digest(&cells)? != recorded {
                let mut label = vec![table.to_string()];
                for i in 0..keys {
                    label.push(match row.get::<_, Value>(n + 1 + i)? {
                        Value::Text(t) => t,
                        Value::Integer(x) => x.to_string(),
                        other => format!("{other:?}"),
                    });
                }
                out.altered.push(label.join("/"));
            }
        }
    }
    Ok(out)
}

/// Refuses a derived-row write when the review tables no longer match the digest the audit log
/// recorded after the last write to them: recording a new digest would hide the change.
fn check_review_unchanged(conn: &Connection) -> Result<()> {
    let events = audit::all(conn)?;
    if let Some(recorded) = last_recorded(&events, "review_digest")
        && review_digest(conn)?.0 != recorded
    {
        return Err(VaultError::Corrupt(
            "the overnight review was changed outside this app since the last save; nothing \
             was written"
                .into(),
        ));
    }
    Ok(())
}

/// Inserts one derived row (content digest computed from exactly the values inserted).
fn insert_derived(
    tx: &Transaction<'_>,
    table: &str,
    cells: Vec<Value>,
    or_ignore: bool,
) -> Result<bool> {
    let (_, columns, _) = DERIVED
        .iter()
        .find(|(t, _, _)| *t == table)
        .ok_or_else(|| VaultError::InvalidInput(format!("unknown review table {table}")))?;
    let digest = row_digest(&cells)?;
    let n = cells.len() + 1;
    let marks = (1..=n)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verb = if or_ignore {
        "INSERT OR IGNORE"
    } else {
        "INSERT OR REPLACE"
    };
    let mut all = cells;
    all.push(Value::Text(digest));
    let changed = tx.execute(
        &format!("{verb} INTO {table} ({columns}, content_sha256) VALUES ({marks})"),
        params_from_iter(all),
    )?;
    Ok(changed > 0)
}

fn text(s: &str) -> Value {
    Value::Text(s.to_string())
}

fn int(n: u64, what: &str) -> Result<Value> {
    Ok(Value::Integer(to_i64(n, what)?))
}

fn boolean(b: bool) -> Value {
    Value::Integer(i64::from(b))
}

// ------------------------------------------------------------------ rows

const RUN_COLUMNS: &str = "id, state, stop_reason, started_utc, updated_utc, finished_utc, \
     opened_utc, stage, plan_json, review_json";

fn run_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<[Option<String>; 10]> {
    let mut out: [Option<String>; 10] = Default::default();
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = r.get(i)?;
    }
    Ok(out)
}

fn into_run(c: [Option<String>; 10]) -> Result<ReviewRun> {
    let need = |v: &Option<String>, what: &str| {
        v.clone()
            .ok_or_else(|| VaultError::Corrupt(format!("review run without {what}")))
    };
    Ok(ReviewRun {
        id: need(&c[0], "id")?,
        state: need(&c[1], "state")?,
        stop_reason: c[2].clone(),
        started_utc: parse_ts(&need(&c[3], "start")?)?,
        updated_utc: parse_ts(&need(&c[4], "update")?)?,
        finished_utc: parse_opt_ts(c[5].clone())?,
        opened_utc: parse_opt_ts(c[6].clone())?,
        stage: need(&c[7], "stage")?,
        plan_json: need(&c[8], "plan")?,
        review_json: c[9].clone(),
    })
}

/// Same rule as `attachments_needing_transcripts`: an `audio/*` MIME type, an audio UTI, or an
/// audio file extension.
fn looks_like_audio(mime: Option<&str>, uti: Option<&str>, name: Option<&str>) -> bool {
    if mime.is_some_and(|m| m.to_ascii_lowercase().starts_with("audio/")) {
        return true;
    }
    if uti.is_some_and(|u| crate::AUDIO_UTIS.contains(&u)) {
        return true;
    }
    name.and_then(|n| n.rsplit_once('.'))
        .is_some_and(|(_, ext)| {
            crate::AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        })
}

fn to_u64(n: i64, what: &str) -> Result<u64> {
    u64::try_from(n).map_err(|_| VaultError::Corrupt(format!("negative {what}")))
}

impl Vault {
    // -------------------------------------------------------------- runs

    /// Starts a new overnight run in state `Running` at `stage`. Audited (`review_started`).
    pub fn begin_run(&mut self, plan_json: &str, stage: &str) -> Result<ReviewRun> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO review_runs (id, state, stop_reason, started_utc, updated_utc,
                finished_utc, opened_utc, stage, plan_json, review_json)
             VALUES (?1, 'Running', NULL, ?2, ?2, NULL, NULL, ?3, ?4, NULL)",
            params![id, fmt_ts(&now), stage, plan_json],
        )?;
        audit::append(&tx, "review_started", &json!({ "run_id": id }))?;
        tx.commit()?;
        self.review_run(&id)?
            .ok_or_else(|| VaultError::Corrupt("the new review run is missing".into()))
    }

    /// One run by id.
    pub fn review_run(&self, id: &str) -> Result<Option<ReviewRun>> {
        self.conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM review_runs WHERE id = ?1"),
                [id],
                run_from_row,
            )
            .optional()?
            .map(into_run)
            .transpose()
    }

    /// Every run, newest first.
    pub fn review_runs(&self) -> Result<Vec<ReviewRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM review_runs ORDER BY started_utc DESC, rowid DESC"
        ))?;
        let rows = stmt
            .query_map([], run_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter().map(into_run).collect()
    }

    /// The newest run in state `Finished`.
    pub fn latest_finished_run(&self) -> Result<Option<ReviewRun>> {
        Ok(self
            .review_runs()?
            .into_iter()
            .find(|r| r.state == "Finished"))
    }

    /// Moves a run to `state` at `stage`. `Paused`, `Failed` and `Finished` are audited
    /// (`review_paused`, `review_failed`, `review_finished`); `Finished` sets `finished_utc`.
    pub fn set_run_state(
        &mut self,
        id: &str,
        state: &str,
        stop_reason: Option<&str>,
        stage: &str,
    ) -> Result<()> {
        let now = fmt_ts(&Utc::now());
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE review_runs SET state = ?2, stop_reason = ?3, stage = ?4, updated_utc = ?5,
                finished_utc = CASE WHEN ?2 = 'Finished' THEN ?5 ELSE finished_utc END
             WHERE id = ?1",
            params![id, state, stop_reason, stage, now],
        )?;
        if changed == 0 {
            return Err(VaultError::NotFound(format!("review run {id}")));
        }
        let action = match state {
            "Paused" => Some("review_paused"),
            "Failed" => Some("review_failed"),
            "Finished" => Some("review_finished"),
            _ => None,
        };
        if let Some(action) = action {
            audit::append(
                &tx,
                action,
                &json!({ "run_id": id, "stage": stage, "reason": stop_reason }),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes the stage a running run is in (bookkeeping, not audited).
    pub fn touch_run(&mut self, id: &str, stage: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE review_runs SET stage = ?2, updated_utc = ?3 WHERE id = ?1",
            params![id, stage, fmt_ts(&Utc::now())],
        )?;
        Ok(())
    }

    /// Stores the run's plan again (the estimate is refined after the speed test).
    pub fn set_run_plan(&mut self, id: &str, plan_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE review_runs SET plan_json = ?2 WHERE id = ?1",
            params![id, plan_json],
        )?;
        Ok(())
    }

    /// Stores the assembled morning review of a run (not evidence; it is rebuilt from the
    /// digested rows, so it is not digested itself).
    pub fn save_review(&mut self, id: &str, review_json: &str) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE review_runs SET review_json = ?2, updated_utc = ?3 WHERE id = ?1",
            params![id, review_json, fmt_ts(&Utc::now())],
        )?;
        if changed == 0 {
            return Err(VaultError::NotFound(format!("review run {id}")));
        }
        Ok(())
    }

    /// Notes the first opening of a run's review. Returns true the first time.
    pub fn mark_review_opened(&mut self, id: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE review_runs SET opened_utc = ?2 WHERE id = ?1 AND opened_utc IS NULL",
            params![id, fmt_ts(&Utc::now())],
        )?;
        Ok(changed > 0)
    }

    // -------------------------------------------------------------- units

    /// True when `unit_key` of run `run_id` is finished (in any end state).
    pub fn unit_done(&self, run_id: &str, unit_key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM review_units WHERE run_id = ?1 AND unit_key = ?2",
                params![run_id, unit_key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Every finished unit of a run, in the order they finished.
    pub fn review_units(&self, run_id: &str) -> Result<Vec<ReviewUnit>> {
        let mut stmt = self.conn.prepare(
            "SELECT unit_key, stage, state, detail, ms, finished_utc FROM review_units
             WHERE run_id = ?1 ORDER BY finished_utc, rowid",
        )?;
        let rows = stmt
            .query_map([run_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(unit_key, stage, state, detail, ms, at)| {
                Ok(ReviewUnit {
                    unit_key,
                    stage,
                    state: UnitState::parse(&state)?,
                    detail,
                    ms: to_u64(ms, "unit time")?,
                    finished_utc: parse_ts(&at)?,
                })
            })
            .collect()
    }

    /// Saves one unit: its derived rows, its unit row and (when it has derived rows) one
    /// `review_saved` audit event with the new `review_digest`, all in ONE transaction. A unit
    /// already saved is refused (`InvalidInput`), so a unit is never half-saved or saved twice.
    pub fn save_unit(&mut self, run_id: &str, unit: &UnitSave) -> Result<()> {
        let now = Utc::now();
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM review_runs WHERE id = ?1)",
            [run_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(VaultError::NotFound(format!("review run {run_id}")));
        }
        let already: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM review_units WHERE run_id = ?1 AND unit_key = ?2)",
            params![run_id, unit.unit_key],
            |r| r.get(0),
        )?;
        if already {
            return Err(VaultError::InvalidInput(format!(
                "unit {} was already saved",
                unit.unit_key
            )));
        }
        if !unit.rows.is_empty() {
            check_review_unchanged(&tx)?;
        }
        let mut added = 0u64;
        for row in &unit.rows {
            let created = fmt_ts(&now);
            let inserted = match row {
                ReviewRow::DocumentText {
                    document_id,
                    method,
                    text: body,
                } => {
                    let held: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM documents WHERE id = ?1)",
                        [document_id],
                        |r| r.get(0),
                    )?;
                    if !held {
                        return Err(VaultError::NotFound(format!("document {document_id}")));
                    }
                    insert_derived(
                        &tx,
                        "document_texts",
                        vec![text(document_id), text(method), text(body), text(&created)],
                        false,
                    )?
                }
                ReviewRow::Answer(a) => insert_derived(
                    &tx,
                    "review_answers",
                    vec![
                        text(run_id),
                        text(&a.starter_id),
                        text(&a.text),
                        text(&a.sources_json),
                        int(a.removed_count, "removed lines")?,
                        int(a.items_considered, "items")?,
                        boolean(a.safety),
                        text(&a.model_id),
                        text(&created),
                    ],
                    false,
                )?,
                ReviewRow::Month(m) => insert_derived(
                    &tx,
                    "review_months",
                    vec![
                        text(run_id),
                        text(&m.month),
                        Value::Integer(i64::from(m.batch)),
                        text(&m.fingerprint),
                        text(&m.notes_json),
                        int(m.message_count, "messages")?,
                        boolean(m.safety),
                        text(&m.model_id),
                        text(&created),
                    ],
                    false,
                )?,
                ReviewRow::Candidate {
                    message_guid,
                    category,
                    quote,
                    model_id,
                } => insert_derived(
                    &tx,
                    "pattern_candidates",
                    vec![
                        text(message_guid),
                        text(category),
                        text(quote),
                        text(run_id),
                        text(model_id),
                        text(&created),
                    ],
                    true,
                )?,
            };
            added += u64::from(inserted);
        }
        tx.execute(
            "INSERT INTO review_units (run_id, unit_key, stage, state, detail, ms, finished_utc)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                run_id,
                unit.unit_key,
                unit.stage,
                unit.state.as_str(),
                unit.detail,
                to_i64(unit.ms, "unit time")?,
                fmt_ts(&now)
            ],
        )?;
        if added > 0 {
            let digest = review_digest(&tx)?;
            audit::append(
                &tx,
                "review_saved",
                &json!({
                    "run_id": run_id,
                    "unit_key": unit.unit_key,
                    "rows": added,
                    "review_digest": digest.0,
                }),
            )?;
        }
        tx.execute(
            "UPDATE review_runs SET updated_utc = ?2 WHERE id = ?1",
            params![run_id, fmt_ts(&now)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Copies one month's rows from an earlier run (same fingerprint: nothing new to read) and
    /// marks `unit_key` as `Copied`, in one transaction. Returns the rows copied.
    pub fn copy_month(
        &mut self,
        from_run: &str,
        to_run: &str,
        month: &str,
        unit_key: &str,
        stage: &str,
    ) -> Result<u64> {
        let rows: Vec<ReviewMonthRow> = self
            .review_months(from_run)?
            .into_iter()
            .filter(|m| m.month == month)
            .collect();
        let save = UnitSave {
            unit_key: unit_key.to_string(),
            stage: stage.to_string(),
            state: UnitState::Copied,
            detail: None,
            ms: 0,
            rows: rows.iter().cloned().map(ReviewRow::Month).collect(),
        };
        self.save_unit(to_run, &save)?;
        Ok(rows.len() as u64)
    }

    // -------------------------------------------------------------- derived rows

    /// The answers saved by a run, by starter id.
    pub fn review_answers(&self, run_id: &str) -> Result<Vec<ReviewAnswerRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT starter_id, text, sources_json, removed_count, items_considered, safety,
                    model_id, created_utc
             FROM review_answers WHERE run_id = ?1 ORDER BY created_utc, starter_id",
        )?;
        let rows = stmt
            .query_map([run_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(
                |(starter_id, text, sources_json, removed, items, safety, model_id, at)| {
                    Ok(ReviewAnswerRow {
                        starter_id,
                        text,
                        sources_json,
                        removed_count: to_u64(removed, "removed lines")?,
                        items_considered: to_u64(items, "items")?,
                        safety,
                        model_id,
                        created_utc: parse_ts(&at)?,
                    })
                },
            )
            .collect()
    }

    /// The month batches saved by a run, oldest month first.
    pub fn review_months(&self, run_id: &str) -> Result<Vec<ReviewMonthRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT month, batch, fingerprint, notes_json, message_count, safety, model_id,
                    created_utc
             FROM review_months WHERE run_id = ?1 ORDER BY month, batch",
        )?;
        let rows = stmt
            .query_map([run_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(
                |(month, batch, fingerprint, notes_json, count, safety, model_id, at)| {
                    Ok(ReviewMonthRow {
                        month,
                        batch: u32::try_from(batch)
                            .map_err(|_| VaultError::Corrupt("bad batch number".into()))?,
                        fingerprint,
                        notes_json,
                        message_count: to_u64(count, "messages")?,
                        safety,
                        model_id,
                        created_utc: parse_ts(&at)?,
                    })
                },
            )
            .collect()
    }

    /// Every pattern candidate with her decision, oldest message first.
    pub fn pattern_candidates(&self) -> Result<Vec<PatternCandidateRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.message_guid, c.category, c.quote, c.first_run_id, c.model_id,
                    c.created_utc, d.decision, d.decided_utc
             FROM pattern_candidates c
             LEFT JOIN pattern_decisions d
                    ON d.message_guid = c.message_guid AND d.category = c.category
             LEFT JOIN (SELECT guid, MIN(sent_utc) AS sent FROM messages GROUP BY guid) m
                    ON m.guid = c.message_guid
             ORDER BY m.sent, c.message_guid, c.category",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(
                |(guid, category, quote, run, model_id, at, decision, decided)| {
                    Ok(PatternCandidateRow {
                        message_guid: guid,
                        category,
                        quote,
                        first_run_id: run,
                        model_id,
                        created_utc: parse_ts(&at)?,
                        decision,
                        decided_utc: parse_opt_ts(decided)?,
                    })
                },
            )
            .collect()
    }

    /// Her decision on one candidate: `Some(Kept)` also adds `tag` to the message (its own
    /// `tag_added` event), `Some(NotRelevant)` sets it aside, `None` (Undo) deletes the decision
    /// and removes the tag only if this decision added it. Audited as `pattern_decision` /
    /// `pattern_decision_undone`.
    pub fn pattern_decide(
        &mut self,
        message_guid: &str,
        category: &str,
        decision: Option<CandidateDecision>,
        tag: &str,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let known: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pattern_candidates
                            WHERE message_guid = ?1 AND category = ?2)",
            params![message_guid, category],
            |r| r.get(0),
        )?;
        if !known {
            return Err(VaultError::NotFound(format!(
                "pattern candidate {message_guid}|{category}"
            )));
        }
        let previous: Option<String> = tx
            .query_row(
                "SELECT decision FROM pattern_decisions WHERE message_guid = ?1 AND category = ?2",
                params![message_guid, category],
                |r| r.get(0),
            )
            .optional()?;
        // Did the decision being replaced add the tag?
        let previous_added_tag = previous.as_deref() == Some("Kept") && {
            let events = audit::all(&tx)?;
            events
                .iter()
                .rev()
                .filter(|e| e.action == "pattern_decision")
                .filter_map(|e| serde_json::from_str::<serde_json::Value>(&e.detail_json).ok())
                .find(|d| d["message_guid"] == message_guid && d["category"] == category)
                .and_then(|d| d["tag_added"].as_bool())
                .unwrap_or(false)
        };
        let remove_tag = |tx: &Transaction<'_>| -> Result<()> {
            let removed = tx.execute(
                "DELETE FROM tags WHERE message_guid = ?1 AND tag = ?2",
                params![message_guid, tag],
            )?;
            if removed > 0 {
                audit::append(
                    tx,
                    "tag_removed",
                    &json!({ "message_guid": message_guid, "tag": tag }),
                )?;
            }
            Ok(())
        };
        let now = fmt_ts(&Utc::now());
        match decision {
            Some(d) => {
                if previous.as_deref() == Some(d.as_str()) {
                    return Ok(());
                }
                if previous_added_tag && d != CandidateDecision::Kept {
                    remove_tag(&tx)?;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO pattern_decisions
                        (message_guid, category, decision, decided_utc)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![message_guid, category, d.as_str(), now],
                )?;
                let mut tag_added = false;
                if d == CandidateDecision::Kept {
                    tag_added = tx.execute(
                        "INSERT OR IGNORE INTO tags (message_guid, tag, added_at_utc)
                         VALUES (?1, ?2, ?3)",
                        params![message_guid, tag, now],
                    )? == 1;
                    if tag_added {
                        audit::append(
                            &tx,
                            "tag_added",
                            &json!({ "message_guid": message_guid, "tag": tag }),
                        )?;
                    }
                }
                audit::append(
                    &tx,
                    "pattern_decision",
                    &json!({
                        "message_guid": message_guid,
                        "category": category,
                        "decision": d.as_str(),
                        "tag": tag,
                        "tag_added": tag_added,
                    }),
                )?;
            }
            None => {
                if previous.is_none() {
                    return Ok(());
                }
                tx.execute(
                    "DELETE FROM pattern_decisions WHERE message_guid = ?1 AND category = ?2",
                    params![message_guid, category],
                )?;
                if previous_added_tag {
                    remove_tag(&tx)?;
                }
                audit::append(
                    &tx,
                    "pattern_decision_undone",
                    &json!({
                        "message_guid": message_guid,
                        "category": category,
                        "was": previous,
                        "tag_removed": previous_added_tag,
                    }),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // -------------------------------------------------------------- document texts

    /// Text read from a document picture by the overnight review, if any.
    pub fn document_text(&self, document_id: &str) -> Result<Option<DocumentTextRow>> {
        self.conn
            .query_row(
                "SELECT document_id, method, text, created_utc FROM document_texts
                 WHERE document_id = ?1",
                [document_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
            .map(|(document_id, method, text, at)| {
                Ok(DocumentTextRow {
                    document_id,
                    method,
                    text,
                    created_utc: parse_ts(&at)?,
                })
            })
            .transpose()
    }

    /// Every text read from document pictures, by document id.
    pub fn document_texts(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT document_id, text FROM document_texts")?;
        let out = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(out)
    }

    /// Documents with no text whose bytes are stored and that are pictures or PDFs, and whose
    /// text the overnight review has not read yet. Oldest import first.
    pub fn documents_needing_text(&self) -> Result<Vec<DocumentNeedingText>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.id, d.title, d.kind, d.mime_type, d.page_count FROM documents d
             WHERE (d.text IS NULL OR trim(d.text) = '')
               AND d.bytes_status = 'stored'
               AND d.kind IN ('image', 'pdf')
               AND NOT EXISTS (SELECT 1 FROM document_texts t WHERE t.document_id = d.id)
             ORDER BY d.seq",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .map(|(id, title, kind, mime_type, pages)| DocumentNeedingText {
                id,
                title,
                kind,
                mime_type,
                page_count: pages.and_then(|p| u32::try_from(p).ok()),
            })
            .collect())
    }

    // -------------------------------------------------------------- reading the case

    /// Every message, light (no edit history, tapbacks or attachment lists), oldest first,
    /// with the machine transcripts of the audio each one carries.
    pub fn review_messages(&self) -> Result<Vec<ReviewMessage>> {
        let mut transcripts: HashMap<String, Vec<(String, String)>> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT a.message_guid, t.attachment_sha256, t.text FROM attachments a
                 JOIN transcripts t ON t.attachment_sha256 = a.sha256
                 WHERE t.id = (SELECT t2.id FROM transcripts t2
                               WHERE t2.attachment_sha256 = a.sha256
                               ORDER BY t2.created_utc DESC, t2.id DESC LIMIT 1)
                 ORDER BY a.message_guid, a.guid",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (guid, sha, body) = row?;
                let list = transcripts.entry(guid).or_default();
                if !list.iter().any(|(s, _)| *s == sha) {
                    list.push((sha, body));
                }
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT guid, chat_guid, sender, is_from_me, sent_utc, text FROM messages
             ORDER BY sent_utc, source_rowid, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(guid, chat_guid, sender, from_me, at, body)| {
                Ok(ReviewMessage {
                    transcripts: transcripts.get(&guid).cloned().unwrap_or_default(),
                    guid,
                    chat_guid,
                    sender,
                    from_me,
                    sent_utc: parse_ts(&at)?,
                    text: body,
                })
            })
            .collect()
    }

    /// Every distinct audio attachment the vault holds bytes for, oldest message first, with
    /// its newest transcript's length (if transcribed).
    pub fn audio_notes(&self) -> Result<Vec<AudioNote>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let needing: std::collections::HashSet<String> = self
            .attachments_needing_transcripts()?
            .into_iter()
            .map(|a| a.sha256.0)
            .collect();
        let mut durations: BTreeMap<String, (i64, bool)> = BTreeMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT attachment_sha256, duration_ms, incomplete FROM transcripts
                 ORDER BY created_utc, id",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })? {
                let (sha, ms, incomplete) = row?;
                durations.insert(sha, (ms, incomplete));
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT a.sha256, a.message_guid, a.transfer_name, a.device_path, a.size_bytes,
                    a.mime_type, a.uti
             FROM attachments a LEFT JOIN messages m ON m.guid = a.message_guid
             WHERE a.bytes_status = 'stored' AND a.sha256 IS NOT NULL
             ORDER BY m.sent_utc, m.id, a.guid",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (sha, message_guid, transfer, device, size, mime, uti) in rows {
            let transcribed = durations.get(&sha).copied();
            let is_audio = transcribed.is_some()
                || needing.contains(&sha)
                || looks_like_audio(
                    mime.as_deref(),
                    uti.as_deref(),
                    transfer.as_deref().or(device.as_deref()),
                );
            if !is_audio || !seen.insert(sha.clone()) {
                continue;
            }
            let file_name = transfer
                .or_else(|| device.and_then(|p| p.rsplit(['/', '\\']).next().map(str::to_string)));
            out.push(AudioNote {
                sha256: sha,
                message_guid,
                file_name,
                size_bytes: size.and_then(|n| u64::try_from(n).ok()),
                transcript_duration_ms: transcribed.and_then(|(ms, _)| u64::try_from(ms).ok()),
                transcript_incomplete: transcribed.is_some_and(|(_, i)| i),
            });
        }
        Ok(out)
    }

    /// When the newest import of anything (messages or documents) happened.
    pub fn last_import_utc(&self) -> Result<Option<DateTime<Utc>>> {
        let at: Option<String> = self.conn.query_row(
            "SELECT MAX(imported_at_utc) FROM extraction_records",
            [],
            |r| r.get(0),
        )?;
        parse_opt_ts(at)
    }

    /// Records that she saved a copy of the review of `run_id` (an AI draft, outside the case)
    /// as `review_copy_saved {run_id, sha256}`. Returns the copy's SHA-256.
    pub fn record_review_copy(&mut self, run_id: &str, bytes: &[u8]) -> Result<Sha256Hex> {
        let sha = Sha256Hex(hex::encode(Sha256::digest(bytes)));
        let tx = self.conn.transaction()?;
        audit::append(
            &tx,
            "review_copy_saved",
            &json!({ "run_id": run_id, "sha256": sha.0 }),
        )?;
        tx.commit()?;
        Ok(sha)
    }

    /// The digest of the derived review tables right now (for tests and the custody record).
    pub fn review_digest(&self) -> Result<Sha256Hex> {
        review_digest(&self.conn)
    }
}
