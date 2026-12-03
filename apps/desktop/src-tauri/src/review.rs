//! Reviewing the open case: overview, timeline, context, documents, people, tags, notes,
//! verification and deleting a case. Each call maps the UI's shapes onto `vault-core`.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use vault_core::{
    CONTEXT_MAX, DateSource, Document, DocumentKind, ItemKind, Note, PageDirection, SecretString,
    TAG_PRESETS, TimelineItem, TimelineQuery, Vault, VaultError,
};

use crate::core::Core;
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::types::{
    CaseHome, CasePath, ContextMode, MessageContext, NextStep, OvernightRunInfo, PathStep,
    PathStepId, PathStepState, People, RunState, TagInfo, TimelineKind, UiCaseOverview,
    UiDestroyReport, UiKindCount, UiPageDirection, UiTagCount, UiTimelineItem, UiTimelinePage,
    UiTimelineQuery, UiVerifyReport, path_string,
};

use crate::util::parse_tz;

/// The document kind a timeline kind count stands for.
fn document_kind(kind: ItemKind) -> Option<DocumentKind> {
    Some(match kind {
        ItemKind::Message => return None,
        ItemKind::Pdf => DocumentKind::Pdf,
        ItemKind::Email => DocumentKind::Email,
        ItemKind::Image => DocumentKind::Image,
        ItemKind::Text => DocumentKind::Text,
        ItemKind::Markdown => DocumentKind::Markdown,
        ItemKind::Csv => DocumentKind::Csv,
        ItemKind::Docx => DocumentKind::Docx,
        ItemKind::OtherDocument => DocumentKind::Other("Other".into()),
        ItemKind::Recording => return None,
    })
}

fn min_opt(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn max_opt(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Maps the UI's timeline query onto the vault's.
/// The timeline searches as the person types, so every plain word is matched as the start of
/// a word: "pick" finds "pickup", "Ale" finds "Alex". Quoted phrases, `AND` / `OR` / `NOT`
/// and words already ending in `*` are left as typed.
pub(crate) fn as_you_type(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut word = String::new();
    let mut in_quote = false;
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            out.push_str(word);
            let operator = matches!(word.as_str(), "AND" | "OR" | "NOT");
            if !operator && !word.ends_with('*') && word.chars().any(char::is_alphanumeric) {
                out.push('*');
            }
            word.clear();
        }
    };
    for c in text.chars() {
        if in_quote {
            out.push(c);
            if c == '"' {
                in_quote = false;
            }
        } else if c == '"' {
            flush(&mut word, &mut out);
            out.push(c);
            in_quote = true;
        } else if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

pub(crate) fn vault_query(q: UiTimelineQuery) -> TimelineQuery {
    let mut kinds = Vec::new();
    for k in &q.kinds {
        match k {
            TimelineKind::Message => kinds.push(ItemKind::Message),
            TimelineKind::Document => kinds.extend(ItemKind::DOCUMENT_KINDS),
            TimelineKind::Recording => kinds.push(ItemKind::Recording),
        }
    }
    kinds.sort();
    kinds.dedup();
    TimelineQuery {
        text: q
            .text
            .filter(|t| !t.trim().is_empty())
            .map(|t| as_you_type(&t)),
        chat_guids: q.chat_guids,
        handle_keys: q.handle_keys,
        kinds,
        since: q.since,
        until: q.until,
        tag: q.tag.filter(|t| !t.trim().is_empty()),
        cursor: q.cursor.filter(|c| !c.is_empty()),
        direction: match q.direction {
            UiPageDirection::Forward => PageDirection::Forward,
            UiPageDirection::Backward => PageDirection::Backward,
        },
        limit: q.limit as usize,
        count_total: true,
    }
}

impl Core {
    /// `case_overview()`.
    pub fn case_overview(&self) -> ApiResult<CaseHome> {
        self.with_vault(|open| {
            let o = open.vault.overview()?;
            let overview = UiCaseOverview {
                case_name: o.case_name,
                message_count: o.messages,
                chat_count: o.chats,
                handle_count: o.people,
                attachment_count: o.attachments,
                document_count: o.documents,
                documents_by_kind: o
                    .counts_by_kind
                    .iter()
                    .filter_map(|k| {
                        document_kind(k.kind).map(|kind| UiKindCount {
                            kind,
                            count: k.count,
                        })
                    })
                    .filter(|k| k.count > 0)
                    .collect(),
                first_utc: min_opt(o.first_message_utc, o.first_document_utc),
                last_utc: max_opt(o.last_message_utc, o.last_document_utc),
                records: o.records.into_iter().map(|r| r.record).collect(),
                tags: o
                    .tags
                    .into_iter()
                    .map(|t| UiTagCount {
                        tag: t.tag,
                        count: t.count,
                    })
                    .collect(),
                recordings: 0,
                recordings_listened: 0,
                recordings_awaiting_names: 0,
            };
            let mut overview = overview;
            for r in open.vault.recordings()? {
                overview.recordings += 1;
                match crate::recordings::summary_in(&open.vault, &r)?.state {
                    crate::recordings::RecordingState::NeedsNames => {
                        overview.recordings_listened += 1;
                        overview.recordings_awaiting_names += 1;
                    }
                    crate::recordings::RecordingState::Listened
                    | crate::recordings::RecordingState::Named => overview.recordings_listened += 1,
                    _ => {}
                }
            }
            let exhibits_made = self.exhibits_made(&open.path);
            let runs = open.vault.review_runs()?;
            let facts = PathFacts {
                messages: overview.message_count,
                chats: overview.chat_count,
                recordings: overview.recordings,
                documents: overview.document_count,
                documents_skipped: self.documents_skipped(&open.path),
                newest: runs.first().map(|r| self.run_info(r)),
                finished: runs
                    .iter()
                    .find(|r| r.state == "Finished")
                    .map(|r| (self.run_info(r), r.opened_utc.is_some())),
                last_import_utc: open.vault.last_import_utc()?,
                exhibits_made,
                tz: parse_tz(&self.settings().default_timezone).ok(),
            };
            let path = case_path(&facts);
            Ok(CaseHome {
                overview,
                exhibits_made,
                next_step: next_step(path.next),
                path,
                overnight: facts.newest,
            })
        })
    }

    /// `timeline(query)`.
    pub fn timeline(&self, query: UiTimelineQuery) -> ApiResult<UiTimelinePage> {
        let q = vault_query(query);
        self.with_vault(|open| {
            let page = open.vault.timeline(&q).map_err(|e| match e {
                VaultError::InvalidInput(_) if q.cursor.is_some() => ApiError::invalid(
                    "The timeline position was not understood. Please reload the timeline.",
                ),
                other => other.into(),
            })?;
            Ok(UiTimelinePage {
                items: page
                    .items
                    .into_iter()
                    .map(|i| {
                        Ok(match i {
                            TimelineItem::Message(m) => UiTimelineItem::Message(m),
                            TimelineItem::Document(d) => UiTimelineItem::Document(d),
                            TimelineItem::Recording(r) => UiTimelineItem::Recording(
                                crate::recordings::summary_in(&open.vault, &r)?,
                            ),
                        })
                    })
                    .collect::<ApiResult<_>>()?,
                next_cursor: page.after,
                prev_cursor: page.before,
                total: page.total.unwrap_or(0),
                transcript_matches: page
                    .transcript_matches
                    .into_iter()
                    .filter(|id| id.starts_with("rec-"))
                    .collect(),
            })
        })
    }

    /// `message_context(guid, mode)`.
    pub fn message_context(&self, guid: &str, mode: &ContextMode) -> ApiResult<MessageContext> {
        let tz = match mode {
            ContextMode::Day { tz } => Some(parse_tz(tz)?),
            ContextMode::Around { .. } => None,
        };
        self.with_vault(|open| {
            let v = &open.vault;
            let anchor = v
                .message(guid)?
                .ok_or_else(|| ApiError::not_found("That message is not in this case."))?;
            let window = match (mode, tz) {
                (ContextMode::Day { .. }, Some(tz)) => v.day_of(guid, &tz)?,
                (ContextMode::Around { n }, _) => {
                    v.context_around(guid, (*n as usize).min(CONTEXT_MAX))?
                }
                (ContextMode::Day { .. }, None) => {
                    return Err(ApiError::invalid("Choose a time zone."));
                }
            };
            let chat = match &anchor.chat_guid {
                Some(g) => v.chats()?.into_iter().find(|c| &c.guid == g),
                None => None,
            };
            let attachments = v.attachments_for(&window.messages)?;
            Ok(MessageContext {
                anchor_guid: anchor.guid,
                chat,
                messages: window.messages,
                attachments,
            })
        })
    }

    /// `document_get(id)`: the whole document, with its text.
    pub fn document_get(&self, id: &str) -> ApiResult<Document> {
        self.with_vault(|open| {
            open.vault
                .document(id)?
                .ok_or_else(|| ApiError::not_found("That document is not in this case."))
        })
    }

    /// `people()`.
    pub fn people(&self) -> ApiResult<People> {
        self.with_vault(|open| {
            Ok(People {
                handles: open.vault.handles()?,
                chats: open.vault.chats()?,
            })
        })
    }

    /// `tags_list()`: the presets and every tag in use, with counts.
    pub fn tags_list(&self) -> ApiResult<Vec<TagInfo>> {
        self.with_vault(|open| {
            let counts: BTreeMap<String, u64> = open
                .vault
                .overview()?
                .tags
                .into_iter()
                .map(|t| (t.tag, t.count))
                .collect();
            Ok(open
                .vault
                .tag_names()?
                .into_iter()
                .map(|tag| TagInfo {
                    count: counts.get(&tag).copied().unwrap_or(0),
                    preset: TAG_PRESETS.contains(&tag.as_str()),
                    tag,
                })
                .collect())
        })
    }

    /// `tags_for(guid)` (a message GUID or a document id).
    pub fn tags_for(&self, guid: &str) -> ApiResult<Vec<String>> {
        self.with_vault(|open| Ok(open.vault.tags_for(guid)?))
    }

    /// `tag_add(guid, tag)`: true when the tag was new on that item.
    pub fn tag_add(&self, guid: &str, tag: &str) -> ApiResult<bool> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(ApiError::invalid("A tag needs a name."));
        }
        self.with_vault_mut(|open| Ok(open.vault.add_tag(guid, tag)?))
    }

    /// `tag_remove(guid, tag)`: true when it was there.
    pub fn tag_remove(&self, guid: &str, tag: &str) -> ApiResult<bool> {
        self.with_vault_mut(|open| Ok(open.vault.remove_tag(guid, tag)?))
    }

    /// `note_add(guid, body)`.
    pub fn note_add(&self, guid: &str, body: &str) -> ApiResult<Note> {
        let body = body.trim();
        if body.is_empty() {
            return Err(ApiError::invalid("The note is empty."));
        }
        self.with_vault_mut(|open| Ok(open.vault.add_note(guid, body)?))
    }

    /// `notes_for(guid)`.
    pub fn notes_for(&self, guid: &str) -> ApiResult<Vec<Note>> {
        self.with_vault(|open| Ok(open.vault.notes_for(guid)?))
    }

    /// `document_set_date(id, date)`: an audited overlay; the found date stays on record.
    pub fn document_set_date(&self, id: &str, date: &str) -> ApiResult<Document> {
        let date = DateTime::parse_from_rfc3339(date.trim())
            .map_err(|_| ApiError::invalid("That date was not understood."))?
            .with_timezone(&Utc);
        self.with_vault_mut(|open| {
            Ok(open
                .vault
                .set_document_date(id, date, DateSource::UserSet)?)
        })
    }

    /// `vault_verify()`.
    pub fn vault_verify(&self) -> ApiResult<UiVerifyReport> {
        self.with_vault(|open| Ok(UiVerifyReport::new(open.vault.verify()?)))
    }

    /// `case_wipe(dir, passphrase)`: checks the passphrase first (a wrong one deletes nothing
    /// and leaves an open case open), closes the case if it is the open one, then deletes the
    /// vault files (stored files first).
    pub fn case_wipe(&self, dir: &Path, passphrase: &SecretString) -> ApiResult<UiDestroyReport> {
        if !dir.join(vault_core::VAULT_JSON).is_file() {
            return Err(ApiError::not_found("There is no case in that folder."));
        }
        match Vault::open(dir, passphrase) {
            Ok(check) => drop(check),
            Err(VaultError::WrongPassphrase) => {
                return Err(ApiError::new(
                    ErrorCode::WrongPassphrase,
                    "That passphrase doesn't match this case. Nothing was deleted.",
                ));
            }
            Err(other) => return Err(other.into()),
        }
        if self.is_open_case(dir) {
            // Its sources, jobs and database connection go first.
            self.lock_case(crate::types::LockReason::User);
        }
        let report = Vault::destroy(dir, passphrase)?;
        self.forget_case(dir);
        Ok(UiDestroyReport {
            path: path_string(&report.dir),
            files_removed: report.blobs_removed + report.files_removed.len() as u64,
            bytes_removed: report.bytes_removed,
        })
    }
}

/// What the guided path is worked out from.
pub(crate) struct PathFacts {
    pub messages: u64,
    pub chats: u64,
    pub recordings: u64,
    pub documents: u64,
    pub documents_skipped: bool,
    /// The newest overnight run (any state).
    pub newest: Option<OvernightRunInfo>,
    /// The newest finished run, and whether its review was opened.
    pub finished: Option<(OvernightRunInfo, bool)>,
    pub last_import_utc: Option<DateTime<Utc>>,
    pub exhibits_made: u64,
    pub tz: Option<chrono_tz::Tz>,
}

/// `9,812 messages`, `1 conversation`.
fn counted(n: u64, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        case_review::count(n),
        if n == 1 { one } else { many }
    )
}

/// The path rules of docs/OVERNIGHT.md section 1.2.
pub(crate) fn case_path(f: &PathFacts) -> CasePath {
    let step =
        |id: PathStepId, number: u32, state: PathStepState, detail: Option<String>| PathStep {
            id,
            number,
            state,
            detail,
        };
    let messages = if f.messages > 0 || f.recordings > 0 {
        let mut parts = Vec::new();
        if f.messages > 0 {
            parts.push(format!(
                "{} from {}",
                counted(f.messages, "message", "messages"),
                counted(f.chats, "conversation", "conversations")
            ));
        }
        if f.recordings > 0 {
            parts.push(counted(f.recordings, "recording", "recordings"));
        }
        step(
            PathStepId::Messages,
            1,
            PathStepState::Done,
            Some(parts.join(", ")),
        )
    } else {
        step(PathStepId::Messages, 1, PathStepState::Todo, None)
    };
    let documents = if f.documents > 0 {
        step(
            PathStepId::Documents,
            2,
            PathStepState::Done,
            Some(counted(f.documents, "document", "documents")),
        )
    } else if f.documents_skipped {
        step(PathStepId::Documents, 2, PathStepState::Skipped, None)
    } else {
        step(
            PathStepId::Documents,
            2,
            PathStepState::Todo,
            Some("Optional".into()),
        )
    };
    let fresh = |finished: &OvernightRunInfo| {
        let at = finished.finished_utc.unwrap_or(finished.updated_utc);
        f.last_import_utc.is_none_or(|i| i <= at)
    };
    let overnight = match (&f.finished, &f.newest) {
        (Some((run, _)), _) if fresh(run) => step(
            PathStepId::Overnight,
            3,
            PathStepState::Done,
            run.finished_utc
                .zip(f.tz)
                .map(|(at, tz)| crate::overnight::finished_words(at, tz)),
        ),
        (_, Some(newest)) if newest.state != RunState::Finished => step(
            PathStepId::Overnight,
            3,
            PathStepState::Todo,
            Some(format!("Stopped at step {} of 6", newest.stage_number)),
        ),
        (Some(_), _) => step(
            PathStepId::Overnight,
            3,
            PathStepState::Todo,
            Some("New messages since your last review".into()),
        ),
        _ => step(PathStepId::Overnight, 3, PathStepState::Todo, None),
    };
    let review = match &f.finished {
        Some((_, true)) => step(PathStepId::Review, 4, PathStepState::Done, None),
        Some((_, false)) => step(
            PathStepId::Review,
            4,
            PathStepState::Todo,
            Some("Ready to read".into()),
        ),
        None => step(PathStepId::Review, 4, PathStepState::Todo, None),
    };
    let exhibit = if f.exhibits_made > 0 {
        step(
            PathStepId::Exhibit,
            5,
            PathStepState::Done,
            Some(format!(
                "{} made",
                counted(f.exhibits_made, "exhibit", "exhibits")
            )),
        )
    } else {
        step(PathStepId::Exhibit, 5, PathStepState::Todo, None)
    };
    let steps = vec![messages, documents, overnight, review, exhibit];
    let next = steps
        .iter()
        .find(|s| s.state == PathStepState::Todo)
        .map(|s| s.id);
    CasePath { steps, next }
}

/// The old one-step suggestion, from the path.
pub(crate) fn next_step(next: Option<PathStepId>) -> NextStep {
    match next {
        Some(PathStepId::Messages) => NextStep::BringInMessages,
        Some(PathStepId::Documents) => NextStep::AddDocuments,
        Some(PathStepId::Overnight) => NextStep::PrepareOvernight,
        Some(PathStepId::Review) => NextStep::ReadReview,
        Some(PathStepId::Exhibit) => NextStep::MakeExhibit,
        None => NextStep::ReviewTimeline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_become_word_starts() {
        assert_eq!(as_you_type("pick"), "pick*");
        assert_eq!(as_you_type("Ale pick"), "Ale* pick*");
        assert_eq!(as_you_type("555-0123"), "555-0123*");
        assert_eq!(as_you_type("pick*"), "pick*");
        assert_eq!(as_you_type("a OR b"), "a* OR b*");
        assert_eq!(
            as_you_type(r#""missed pickup" fri"#),
            r#""missed pickup" fri*"#
        );
        assert_eq!(as_you_type("!!! x"), "!!! x*");
        assert_eq!(as_you_type(r#"say "hi"#), r#"say* "hi"#);
    }

    fn info(
        state: RunState,
        stage_number: u32,
        finished: Option<DateTime<Utc>>,
    ) -> OvernightRunInfo {
        let at = DateTime::parse_from_rfc3339("2024-06-04T11:10:00Z")
            .expect("time")
            .with_timezone(&Utc);
        OvernightRunInfo {
            run_id: "run".into(),
            state,
            stop_reason: None,
            started_utc: at,
            updated_utc: at,
            finished_utc: finished,
            stage: crate::types::OvernightStageId::ALL[(stage_number - 1) as usize],
            stage_number,
            stage_label: String::new(),
        }
    }

    #[test]
    fn the_path_follows_section_1_2() {
        let mut f = PathFacts {
            messages: 0,
            chats: 0,
            recordings: 0,
            documents: 0,
            documents_skipped: false,
            newest: None,
            finished: None,
            last_import_utc: None,
            exhibits_made: 0,
            tz: Some(chrono_tz::America::Chicago),
        };
        assert_eq!(case_path(&f).next, Some(PathStepId::Messages));
        assert_eq!(next_step(case_path(&f).next), NextStep::BringInMessages);

        f.messages = 9_812;
        f.chats = 3;
        let p = case_path(&f);
        assert_eq!(
            p.steps[0].detail.as_deref(),
            Some("9,812 messages from 3 conversations")
        );
        assert_eq!(p.next, Some(PathStepId::Documents));
        assert_eq!(p.steps[1].detail.as_deref(), Some("Optional"));

        f.documents_skipped = true;
        let p = case_path(&f);
        assert_eq!(p.steps[1].state, PathStepState::Skipped);
        assert_eq!(p.next, Some(PathStepId::Overnight));

        let stopped = info(RunState::Stopped, 3, None);
        f.newest = Some(stopped);
        let p = case_path(&f);
        assert_eq!(p.steps[2].detail.as_deref(), Some("Stopped at step 3 of 6"));

        let at = DateTime::parse_from_rfc3339("2024-06-04T11:10:00Z")
            .expect("time")
            .with_timezone(&Utc);
        let done = info(RunState::Finished, 6, Some(at));
        f.newest = Some(done.clone());
        f.finished = Some((done.clone(), false));
        f.last_import_utc = Some(at - chrono::Duration::hours(10));
        let p = case_path(&f);
        assert_eq!(p.steps[2].state, PathStepState::Done);
        assert_eq!(
            p.steps[2].detail.as_deref(),
            Some("Finished Tuesday 6:10 AM")
        );
        assert_eq!(p.next, Some(PathStepId::Review));
        assert_eq!(p.steps[3].detail.as_deref(), Some("Ready to read"));

        f.finished = Some((done.clone(), true));
        assert_eq!(case_path(&f).next, Some(PathStepId::Exhibit));

        // Something brought in after the run: step 3 is to do again.
        f.last_import_utc = Some(at + chrono::Duration::hours(1));
        let p = case_path(&f);
        assert_eq!(p.steps[2].state, PathStepState::Todo);
        assert_eq!(
            p.steps[2].detail.as_deref(),
            Some("New messages since your last review")
        );
        assert_eq!(p.steps[3].state, PathStepState::Done);

        f.last_import_utc = None;
        f.exhibits_made = 2;
        let p = case_path(&f);
        assert_eq!(p.steps[4].detail.as_deref(), Some("2 exhibits made"));
        assert_eq!(p.next, None);
        assert_eq!(next_step(p.next), NextStep::ReviewTimeline);
    }
}
