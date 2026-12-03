//! Exhibits: counting what a choice would include (`export_preview`) and making the files
//! (`export_run`): `Exhibit <L>.pdf`, `chain-of-custody.json`, `messages.csv`, a copy of each
//! listed document under `documents/`, and `SHA256SUMS`, in a new folder inside the one the
//! person chose. Files are never overwritten.
//!
//! Options (`ExportSpec`): copies of the documents with the page numbers the court uses
//! (`Exhibit <L> documents/`, numbered on from the PDF's last page; on unless turned off), the
//! list of events for Word and for Excel (`Exhibit <L> chronology.docx/.xlsx`), and her private
//! notes in that list (off unless she asks). Voice notes with a machine transcript show it
//! under the audio in the PDF, headed "Machine-made transcript: check it against the audio."
//! and the transcript's notice, and the custody JSON lists every transcript shown.
//!
//! The custody additions (vault check, audit head, companion files) follow
//! `apps/cli/src/export.rs`.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use export_engine::{
    DocumentCopies, DocumentOriginal, ExhibitExtras, ExportRequest, ItemAnnotations, PacketMessage,
    PacketRole, TaggedPacket, TranscriptInput, chronology_file_names, chronology_rows,
    document_copies_json, exhibit_custody_json, make_document_copies, owner_number,
    render_exhibit_pdf, transcripts_from_vault, write_chronology_docx, write_chronology_xlsx,
    write_exhibit_csv,
};
use serde_json::{Value, json};
use vault_core::hash::{hash_file, sha256_bytes};
use vault_core::{
    AttachmentBytes, Chat, Document, EXHIBIT_CONTEXT_MAX, ExhibitSelection, Handle, MessageQuery,
    SelectedMessage, SelectionRole, Vault,
};

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::types::{
    ExportDone, ExportFileKind, ExportPreview, ExportProgress, ExportResult, ExportSpec,
    ExportStage, ExportedFile, JobStarted, path_string,
};
use crate::util::{
    TOOL_NAME, TOOL_VERSION, parse_tz, plural, safe_file_name, unique_dir, write_new,
};

/// Custody record file name.
pub const CUSTODY_FILE: &str = "chain-of-custody.json";
/// One row per message.
pub const CSV_FILE: &str = "messages.csv";
/// `shasum -a 256 -c SHA256SUMS` checks every file.
pub const SUMS_FILE: &str = "SHA256SUMS";
/// Folder for copies of the listed documents.
pub const DOCUMENTS_DIR: &str = "documents";

/// Exhibit labels end up in file names, so only plain characters are allowed.
fn check_label(label: &str) -> ApiResult<()> {
    let ok = !label.is_empty()
        && label.len() <= 16
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(ApiError::invalid(
            "The exhibit label can only use letters and numbers, for example A or 12.",
        ))
    }
}

/// Everything an exhibit is made from.
struct Gathered {
    input: TranscriptInput,
    extras: ExhibitExtras,
    preview: ExportPreview,
    description: String,
    default_title: Option<String>,
}

fn person(h: &Handle) -> String {
    match h.display_name.as_deref().filter(|n| !n.trim().is_empty()) {
        Some(name) if !h.raw.is_empty() => format!("{name} ({})", h.raw),
        Some(name) => name.to_string(),
        None => h.raw.clone(),
    }
}

fn chat_words(chat: &Chat, handles: &HashMap<&str, &Handle>) -> String {
    let name = chat
        .display_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| {
            chat.participants
                .iter()
                .map(|p| {
                    handles
                        .get(p.as_str())
                        .map_or_else(|| p.clone(), |h| person(h))
                })
                .collect::<Vec<_>>()
                .join(", ")
        });
    format!("\"{name}\" ({})", chat.guid)
}

/// Collects the messages, documents and counts for `spec` from the open vault.
fn gather(vault: &Vault, spec: &ExportSpec, tz: Tz) -> ApiResult<Gathered> {
    let sel = &spec.selection;
    if sel.context > EXHIBIT_CONTEXT_MAX {
        return Err(ApiError::invalid(format!(
            "Context can be at most {EXHIBIT_CONTEXT_MAX} messages on each side."
        )));
    }
    if let (Some(a), Some(b)) = (sel.since, sel.until)
        && a >= b
    {
        return Err(ApiError::invalid(
            "The start date is after the end date. Check the dates and try again.",
        ));
    }
    let tags: Vec<String> = sel
        .tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    // Dates alone never pick messages: a documents-only exhibit sends no conversations and
    // no tags.
    let wants_messages =
        !sel.chat_guids.is_empty() || !sel.handle_keys.is_empty() || !tags.is_empty();
    let mut selected: Vec<SelectedMessage> = if wants_messages {
        vault.select_for_exhibit(&ExhibitSelection {
            chat_guids: sel.chat_guids.clone(),
            handle_keys: sel.handle_keys.clone(),
            since: sel.since,
            until: sel.until,
            tags: tags.clone(),
            message_guids: Vec::new(),
            context: sel.context,
        })?
    } else {
        Vec::new()
    };
    // A GUID stored in two chats appears once.
    let mut seen = HashSet::new();
    selected.retain(|s| seen.insert(s.message.guid.clone()));

    let is_packet = !tags.is_empty() || selected.iter().any(|s| s.role == SelectionRole::Context);
    let packet = if is_packet {
        let mut packet = build_packet(vault, &selected, &tags, sel.context)?;
        if !spec.print_tag_names {
            // Tag names stay in the case file; the exhibit says only which were chosen.
            packet.selected_by_tags.clear();
            for m in &mut packet.messages {
                m.tags.clear();
            }
        }
        Some(packet)
    } else {
        None
    };

    // Documents, in time order (undated last), numbered D-1, D-2, ... on the cover.
    let mut documents: Vec<Document> = Vec::new();
    let mut doc_seen = HashSet::new();
    for id in &spec.document_ids {
        if !doc_seen.insert(id.as_str()) {
            continue;
        }
        let doc = vault.document(id)?.ok_or_else(|| {
            ApiError::not_found(
                "One of the chosen documents is no longer in this case. Go back and choose \
                 again.",
            )
        })?;
        documents.push(doc);
    }
    documents.sort_by(|a, b| {
        (
            a.document_date_utc.is_none(),
            a.document_date_utc,
            &a.title,
            &a.id,
        )
            .cmp(&(
                b.document_date_utc.is_none(),
                b.document_date_utc,
                &b.title,
                &b.id,
            ))
    });

    // Recordings, in shown-time order (no time last), numbered R-1, R-2, ...
    let mut recs: Vec<vault_core::Recording> = Vec::new();
    let mut rec_seen = HashSet::new();
    for id in &spec.recording_ids {
        if !rec_seen.insert(id.as_str()) {
            continue;
        }
        recs.push(vault.recording(id).map_err(|_| {
            ApiError::not_found(
                "One of the chosen recordings is no longer in this case. Go back and choose \
                 again.",
            )
        })?);
    }
    recs.sort_by(|a, b| {
        (a.shown_utc().is_none(), a.shown_utc(), &a.title, &a.id).cmp(&(
            b.shown_utc().is_none(),
            b.shown_utc(),
            &b.title,
            &b.id,
        ))
    });
    let person_names: BTreeMap<String, String> = vault
        .handles()?
        .into_iter()
        .map(|h| {
            let name = h
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| h.raw.clone());
            (h.key, name)
        })
        .collect();
    let all_records = vault.extraction_records()?;
    let mut taken_names = HashSet::new();
    let mut recordings = Vec::new();
    let mut stale_recordings = 0u64;
    let mut recording_audio_bytes = 0u64;
    for (i, r) in recs.into_iter().enumerate() {
        let turns = vault.recording_turns(&r.id)?;
        if turns.as_ref().is_some_and(|t| t.stale) {
            stale_recordings += 1;
        }
        let separation_ids = vault
            .separation(&r.id)?
            .filter(|(_, m)| !m.stale)
            .map(|(_, m)| m.ids);
        let device = all_records
            .iter()
            .find(|x| x.id == r.first_record_id)
            .and_then(|x| x.device.as_ref())
            .and_then(|d| d.device_name.clone());
        let audio_file_in_exhibit = spec.include_recording_audio.then(|| {
            recording_audio_bytes += r.size_bytes;
            export_engine::recording_audio_name(
                i + 1,
                &r.file_name,
                spec.print_recording_titles,
                &mut taken_names,
            )
        });
        recordings.push(export_engine::RecordingExhibit {
            source_words: export_engine::recording_source_words(
                &r,
                device.as_deref(),
                spec.print_recording_titles,
            ),
            source_record_id: r.first_record_id.clone(),
            source_paths: vault
                .recording_sources(&r.id)?
                .into_iter()
                .map(|(_, p)| p)
                .collect(),
            turns,
            person_names: person_names.clone(),
            audio_file_in_exhibit,
            separation_ids,
            print_title: spec.print_recording_titles,
            recording: r,
        });
    }

    let messages: Vec<_> = selected.iter().map(|s| s.message.clone()).collect();
    let attachments = vault.attachments_for(&messages)?;
    let chat_guids: BTreeSet<&str> = messages
        .iter()
        .filter_map(|m| m.chat_guid.as_deref())
        .collect();
    let chats: Vec<Chat> = vault
        .chats()?
        .into_iter()
        .filter(|c| chat_guids.contains(c.guid.as_str()))
        .collect();
    let mut wanted_keys: BTreeSet<&str> = BTreeSet::new();
    for m in &messages {
        wanted_keys.extend(m.sender.as_deref());
        wanted_keys.extend(m.tapbacks.iter().filter_map(|t| t.from.as_deref()));
    }
    for c in &chats {
        wanted_keys.extend(c.participants.iter().map(String::as_str));
    }
    let handles: Vec<Handle> = vault
        .handles()?
        .into_iter()
        .filter(|h| wanted_keys.contains(h.key.as_str()))
        .collect();
    let mut attachment_problems = BTreeMap::new();
    for a in &attachments {
        if let Some(state @ (AttachmentBytes::HashMismatch | AttachmentBytes::Unreadable)) =
            vault.attachment_bytes(&a.guid)?
        {
            attachment_problems.insert(a.guid.clone(), state.words().to_string());
        }
    }
    let missing_attachments = attachments
        .iter()
        .filter(|a| a.missing || attachment_problems.contains_key(&a.guid))
        .count() as u64;
    let mut docs_without_file = 0u64;
    for d in &documents {
        if !vault.has_blob(&d.sha256)? {
            docs_without_file += 1;
        }
    }

    // Counts and words.
    let handle_map: HashMap<&str, &Handle> = handles.iter().map(|h| (h.key.as_str(), h)).collect();
    let selected_count = selected
        .iter()
        .filter(|s| s.role == SelectionRole::Selected)
        .count() as u64;
    let context_count = selected.len() as u64 - selected_count;
    let gaps = packet.as_ref().map_or(0, |p| {
        p.messages
            .iter()
            .map(|m| u64::from(m.omitted_before > 0) + u64::from(m.omitted_after > 0))
            .sum()
    });
    let dated = messages
        .iter()
        .map(|m| m.sent_utc)
        .chain(documents.iter().filter_map(|d| d.document_date_utc))
        .chain(recordings.iter().filter_map(|r| r.recording.shown_utc()));
    let first_utc: Option<DateTime<Utc>> = dated.clone().min();
    let last_utc: Option<DateTime<Utc>> = dated.max();

    let mut warnings = Vec::new();
    if stale_recordings > 0 {
        warnings.push(format!(
            "{} Who is speaking? again (they were listened to again), so their speaker labels \
             are left out.",
            plural(stale_recordings, "recording needs", "recordings need")
        ));
    }
    // Recordings with a voice she has not answered "Who is speaking?" for.
    let unnamed = recordings
        .iter()
        .filter(|r| {
            r.turns.as_ref().is_some_and(|t| {
                t.separated
                    && !t.stale
                    && t.turns.iter().any(|x| x.voice > 0 && x.decision.is_none())
            })
        })
        .count() as u64;
    if unnamed > 0 {
        warnings.push(format!(
            "{} voices that are not named yet. {} transcript shows them as Voice 1, Voice 2.",
            plural(unnamed, "recording has", "recordings have"),
            if unnamed == 1 { "Its" } else { "Their" }
        ));
    }
    let unchecked = recordings
        .iter()
        .filter(|r| r.recording.time_unchecked())
        .count() as u64;
    if unchecked > 0 {
        warnings.push(format!(
            "{} a recorded time you have not checked. The exhibit prints \"Not checked\" next \
             to {}. You can check it on the recording's page.",
            plural(unchecked, "recording has", "recordings have"),
            if unchecked == 1 { "it" } else { "each one" }
        ));
    }
    if messages.is_empty() && documents.is_empty() && recordings.is_empty() {
        warnings.push("Nothing matches these choices yet.".to_string());
    } else if wants_messages && messages.is_empty() {
        warnings.push(
            "No messages match these choices; only the documents would be listed.".to_string(),
        );
    }
    if missing_attachments > 0 {
        warnings.push(format!(
            "{} listed in these messages {} missing from the source or could not be read. The \
             PDF says so where each one belongs.",
            plural(missing_attachments, "attachment was", "attachments were"),
            if missing_attachments == 1 {
                "is"
            } else {
                "are"
            },
        ));
    }
    if docs_without_file > 0 {
        warnings.push(format!(
            "{} no stored copy of the original file. {} listed with its SHA-256 but not copied \
             next to the exhibit.",
            plural(docs_without_file, "document has", "documents have"),
            if docs_without_file == 1 {
                "It is"
            } else {
                "They are"
            },
        ));
    }

    let mut parts = Vec::new();
    if !sel.chat_guids.is_empty() {
        let named: Vec<String> = sel
            .chat_guids
            .iter()
            .map(|g| {
                chats
                    .iter()
                    .find(|c| &c.guid == g)
                    .map_or_else(|| g.clone(), |c| chat_words(c, &handle_map))
            })
            .collect();
        parts.push(format!("conversations {}", named.join(", ")));
    }
    if !sel.handle_keys.is_empty() {
        parts.push(format!("every chat with {}", sel.handle_keys.join(", ")));
    }
    if !tags.is_empty() && !spec.print_tag_names {
        parts.push(format!(
            "messages the device owner chose, with {} of context on each side",
            plural(u64::from(sel.context), "message", "messages")
        ));
    } else if !tags.is_empty() {
        parts.push(format!(
            "messages tagged {} with {} of context on each side",
            tags.iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(" or "),
            plural(u64::from(sel.context), "message", "messages")
        ));
    }
    if !documents.is_empty() {
        parts.push(plural(documents.len() as u64, "document", "documents"));
    }
    if !recordings.is_empty() {
        parts.push(plural(
            recordings.len() as u64,
            "recorded conversation",
            "recorded conversations",
        ));
    }
    let fmt = |t: DateTime<Utc>| {
        format!(
            "{} ({})",
            t.with_timezone(&tz).format("%Y-%m-%d %H:%M %Z"),
            t.format("%Y-%m-%dT%H:%M:%SZ")
        )
    };
    let range = match (sel.since, sel.until) {
        (None, None) => "all dates".to_string(),
        (Some(a), None) => format!("from {}", fmt(a)),
        (None, Some(b)) => format!("before {}", fmt(b)),
        (Some(a), Some(b)) => format!("from {} to before {}", fmt(a), fmt(b)),
    };
    let description = format!(
        "{}; {range}; times shown in {tz}",
        if parts.is_empty() {
            "nothing".to_string()
        } else {
            parts.join("; ")
        }
    );

    let owner = owner_number(&vault.extraction_records()?);
    let people: BTreeSet<String> = chats
        .iter()
        .flat_map(|c| c.participants.iter())
        .filter_map(|k| handle_map.get(k.as_str()))
        .filter(|h| owner.as_deref() != Some(h.raw.as_str()))
        .map(|h| h.display_name.clone().unwrap_or_else(|| h.raw.clone()))
        .collect();
    let default_title = (!people.is_empty()).then(|| {
        format!(
            "Messages with {}",
            people.into_iter().collect::<Vec<_>>().join(", ")
        )
    });

    let preview = ExportPreview {
        selected_messages: selected_count,
        context_messages: context_count,
        gaps,
        documents: documents.len() as u64,
        attachments: attachments.len() as u64,
        first_utc,
        last_utc,
        bates_prefix: format!("EX-{}-", spec.exhibit_label.trim()),
        warnings,
        recordings: recordings.len() as u64,
        recording_audio_bytes,
    };
    let records = vault.extraction_records()?;
    let transcripts = transcripts_from_vault(vault, &attachments)?;
    let input = TranscriptInput {
        owner_handle: owner_number(&records),
        records,
        handles,
        chats,
        messages,
        attachments,
        owner_label: "Device owner".to_string(),
        attachment_problems,
        transcripts,
    };
    Ok(Gathered {
        input,
        extras: ExhibitExtras {
            packet,
            documents,
            recordings,
        },
        preview,
        description,
        default_title,
    })
}

/// The packet for export-engine: roles, tags and gaps. `select_for_exhibit` counts gaps
/// between included messages; the gap before a chat's first included message and after its
/// last one are counted here from the chat's full message order.
fn build_packet(
    vault: &Vault,
    selected: &[SelectedMessage],
    tags: &[String],
    context: u32,
) -> ApiResult<TaggedPacket> {
    let mut messages: Vec<PacketMessage> = selected
        .iter()
        .map(|s| PacketMessage {
            guid: s.message.guid.clone(),
            role: match s.role {
                SelectionRole::Selected => PacketRole::Selected,
                SelectionRole::Context => PacketRole::Context,
            },
            tags: s.tags.clone(),
            omitted_before: s.omitted_before,
            omitted_after: 0,
        })
        .collect();
    // First and last packet index per chat.
    let mut ends: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (i, s) in selected.iter().enumerate() {
        if let Some(chat) = s.message.chat_guid.as_deref() {
            ends.entry(chat).and_modify(|e| e.1 = i).or_insert((i, i));
        }
    }
    for (chat, (first, last)) in ends {
        let order = vault.messages(&MessageQuery {
            chat_guids: vec![chat.to_string()],
            ..MessageQuery::default()
        })?;
        let pos = |guid: &str| order.iter().position(|m| m.guid == guid);
        if let Some(p) = pos(&messages[first].guid) {
            messages[first].omitted_before = p as u64;
        }
        if let Some(p) = pos(&messages[last].guid) {
            messages[last].omitted_after = (order.len() - 1 - p) as u64;
        }
    }
    Ok(TaggedPacket {
        context_messages: context,
        selected_by_tags: tags.to_vec(),
        messages,
    })
}

impl Core {
    /// `export_preview(spec)`: the counts the exhibit would have.
    pub fn export_preview(&self, spec: &ExportSpec) -> ApiResult<ExportPreview> {
        check_label(spec.exhibit_label.trim())?;
        let tz = parse_tz(&spec.timezone)?;
        self.with_vault(|open| Ok(gather(&open.vault, spec, tz)?.preview))
    }

    /// `export_run(spec)`: makes the exhibit on a worker thread.
    pub fn export_run(self: &Arc<Self>, spec: ExportSpec) -> ApiResult<JobStarted> {
        check_label(spec.exhibit_label.trim())?;
        parse_tz(&spec.timezone)?;
        self.with_vault(|_| Ok(()))?;
        let out = spec
            .out_dir
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| ApiError::invalid("Choose a folder for the exhibit."))?;
        if !out.is_dir() {
            return Err(ApiError::not_found(
                "That folder does not exist any more. Choose another folder for the exhibit.",
            ));
        }
        self.start_job(JobKind::Export, move |core, ctx| {
            let done = match run_export(core, ctx, &spec, &out) {
                Ok(result) => {
                    core.with_vault(|open| {
                        core.count_exhibit(&open.path);
                        Ok(())
                    })
                    .ok();
                    ExportDone {
                        job: ctx.id.clone(),
                        result: Some(result),
                        error: None,
                    }
                }
                Err(err) => ExportDone {
                    job: ctx.id.clone(),
                    result: None,
                    error: Some(err),
                },
            };
            core.emit("export-done", &done);
        })
    }
}

fn progress(core: &Core, ctx: &JobCtx, stage: ExportStage, done: u64, total: u64, msg: &str) {
    core.emit(
        "export-progress",
        &ExportProgress {
            job: ctx.id.clone(),
            stage,
            done,
            total,
            message: (!msg.is_empty()).then(|| msg.to_string()),
        },
    );
}

fn no_files() -> ApiError {
    ApiError::cancelled("Stopped. No files were written.")
}

/// Facts about the vault recorded in the custody JSON, and the tags and notes the chronology
/// lists.
struct VaultFacts {
    case_name: String,
    case_id: String,
    vault_json: Value,
    annotations: ItemAnnotations,
}

/// Tags (and, when asked, private notes) of every message and document in the exhibit.
fn annotations(
    vault: &Vault,
    gathered: &Gathered,
    tag_names: bool,
    private_notes: bool,
) -> ApiResult<ItemAnnotations> {
    let mut out = ItemAnnotations::default();
    let ids = gathered
        .input
        .messages
        .iter()
        .map(|m| m.guid.as_str())
        .chain(gathered.extras.documents.iter().map(|d| d.id.as_str()));
    for id in ids {
        if tag_names {
            let tags = vault.tags_for(id)?;
            if !tags.is_empty() {
                out.tags.insert(id.to_string(), tags);
            }
        }
        if private_notes {
            let notes: Vec<String> = vault.notes_for(id)?.into_iter().map(|n| n.body).collect();
            if !notes.is_empty() {
                out.private_notes.insert(id.to_string(), notes);
            }
        }
    }
    Ok(out)
}

fn run_export(core: &Core, ctx: &JobCtx, spec: &ExportSpec, out: &Path) -> ApiResult<ExportResult> {
    let label = spec.exhibit_label.trim().to_string();
    let tz = parse_tz(&spec.timezone)?;
    progress(
        core,
        ctx,
        ExportStage::Gathering,
        0,
        2,
        "Checking the case's stored files",
    );
    let (gathered, facts) = core.with_vault(|open| {
        let report = open.vault.verify()?;
        if !report.is_ok() {
            return Err(ApiError::internal(
                "This case did not pass its own check, so no exhibit was made. Use \"Check \
                 this case\" in Settings to see what is wrong.",
            ));
        }
        let audit_head = open
            .vault
            .audit_log()?
            .last()
            .map(|e| e.hash.0.clone())
            .unwrap_or_default();
        let gathered = gather(&open.vault, spec, tz)?;
        let wants_chronology = spec.chronology_docx || spec.chronology_xlsx;
        let facts = VaultFacts {
            case_name: open.vault.case_name().to_string(),
            case_id: open.vault.config().case_id.clone(),
            vault_json: json!({
                "case_id": open.vault.config().case_id,
                "verified_before_export": true,
                "stored_files_checked": report.blobs_checked,
                "messages_checked": report.messages_checked,
                "documents_checked": report.documents_checked,
                "raw_digest_matches": report.raw_digest_matches,
                "transcripts_checked": report.transcripts_checked,
                "transcript_digest_matches": report.transcript_digest_matches,
                "audit_entries": report.audit_entries,
                "audit_head_hash": audit_head,
            }),
            annotations: if wants_chronology {
                annotations(
                    &open.vault,
                    &gathered,
                    spec.print_tag_names,
                    spec.chronology_private_notes,
                )?
            } else {
                ItemAnnotations::default()
            },
        };
        Ok((gathered, facts))
    })?;
    progress(
        core,
        ctx,
        ExportStage::Gathering,
        2,
        2,
        "Collecting messages and documents",
    );
    let Gathered {
        input,
        extras,
        description,
        default_title,
        ..
    } = gathered;
    if input.messages.is_empty() && extras.documents.is_empty() && extras.recordings.is_empty() {
        return Err(ApiError::invalid(
            "Nothing matches these choices, so there is nothing to put in the exhibit.",
        ));
    }
    if ctx.cancelled() {
        return Err(no_files());
    }

    let mut req = ExportRequest::new(&facts.case_name, &label, tz, Utc::now());
    req.bates_start = u64::from(spec.bates_start.max(1));
    req.title = spec
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .or(default_title);
    req.export_selection = Some(description);
    req.include_image_appendix = spec.include_image_appendix;
    req.include_document_copies = spec.stamped_copies;
    req.include_private_notes = spec.chronology_private_notes;
    req.tool_name = TOOL_NAME.to_string();
    req.tool_version = TOOL_VERSION.to_string();
    req.validate()?;

    progress(
        core,
        ctx,
        ExportStage::Rendering,
        0,
        1,
        &format!(
            "Laying out {} and {}",
            plural(input.messages.len() as u64, "message", "messages"),
            plural(extras.documents.len() as u64, "document", "documents")
        ),
    );
    // Pictures are read one at a time, so the case stays usable while the PDF is laid out.
    let case_gone = Cell::new(false);
    let blobs = |h: &vault_core::Sha256Hex| -> Option<Vec<u8>> {
        match core.with_vault(|open| Ok(open.vault.read_blob(h).ok())) {
            Ok(bytes) => bytes,
            Err(_) => {
                case_gone.set(true);
                None
            }
        }
    };
    let pdf = render_exhibit_pdf(&input, &extras, &req, &blobs)?;
    if case_gone.get() {
        return Err(ApiError::new(
            ErrorCode::NoCaseOpen,
            "The case locked while the exhibit was being made. Unlock it and try again. No \
             files were written.",
        ));
    }
    if ctx.cancelled() {
        return Err(no_files());
    }
    progress(
        core,
        ctx,
        ExportStage::Rendering,
        1,
        1,
        &format!(
            "{} laid out",
            plural(u64::from(pdf.page_count), "page", "pages")
        ),
    );

    // Writing: a new folder, removed again if anything fails half way.
    let dir = unique_dir(out, &format!("Exhibit {label}"));
    fs::create_dir(&dir).map_err(|e| ApiError::io("create the exhibit folder", &e))?;
    let outputs = Outputs {
        chronology_docx: spec.chronology_docx,
        chronology_xlsx: spec.chronology_xlsx,
    };
    let written = write_files(
        core, ctx, &dir, &label, &input, &extras, &req, &pdf, &facts, outputs,
    );
    match written {
        Ok(result) => Ok(result),
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            Err(err)
        }
    }
}

/// The optional files besides the PDF, custody record, CSV and originals.
#[derive(Clone, Copy)]
struct Outputs {
    chronology_docx: bool,
    chronology_xlsx: bool,
}

#[allow(clippy::too_many_arguments)]
fn write_files(
    core: &Core,
    ctx: &JobCtx,
    dir: &Path,
    label: &str,
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: &export_engine::RenderedPdf,
    facts: &VaultFacts,
    outputs: Outputs,
) -> ApiResult<ExportResult> {
    let pdf_name = format!("Exhibit {label}.pdf");
    let doc_count = extras.documents.len() as u64;
    let copies_wanted = req.include_document_copies && doc_count > 0;
    let steps = 3
        + doc_count
        + u64::from(copies_wanted)
        + u64::from(outputs.chronology_docx || outputs.chronology_xlsx);
    progress(core, ctx, ExportStage::Writing, 0, steps, "Writing the PDF");
    let write = |name: &Path, bytes: &[u8]| {
        write_new(&dir.join(name), bytes).map_err(|e| ApiError::io("save the exhibit files", &e))
    };
    write(Path::new(&pdf_name), &pdf.bytes)?;

    let mut csv_bytes = Vec::new();
    write_exhibit_csv(input, extras, req, Some(pdf), &mut csv_bytes)?;
    write(Path::new(CSV_FILE), &csv_bytes)?;
    progress(
        core,
        ctx,
        ExportStage::Writing,
        2,
        steps,
        "Copying documents",
    );

    // Copies of the listed documents, checked against their SHA-256 on the way out.
    let mut companions = vec![json!({
        "name": CSV_FILE,
        "sha256": sha256_bytes(&csv_bytes),
        "size_bytes": csv_bytes.len(),
    })];
    let mut sum_names: Vec<(String, ExportFileKind)> = vec![
        (pdf_name.clone(), ExportFileKind::Pdf),
        (CUSTODY_FILE.into(), ExportFileKind::CustodyJson),
        (CSV_FILE.into(), ExportFileKind::Csv),
    ];
    // The originals' bytes, by position, for the stamped copies (empty: no stored copy).
    let mut originals: Vec<Vec<u8>> = vec![Vec::new(); extras.documents.len()];
    if !extras.documents.is_empty() {
        let docs_dir = dir.join(DOCUMENTS_DIR);
        fs::create_dir(&docs_dir).map_err(|e| ApiError::io("create the documents folder", &e))?;
        for (i, doc) in extras.documents.iter().enumerate() {
            if ctx.cancelled() {
                return Err(no_files());
            }
            let bytes = match core.with_vault(|open| Ok(open.vault.document_bytes(&doc.id))) {
                Ok(Ok(bytes)) => bytes,
                // No stored copy (listed only), already warned about in the preview.
                Ok(Err(_)) => continue,
                Err(_) => {
                    return Err(ApiError::new(
                        ErrorCode::NoCaseOpen,
                        "The case locked while the exhibit was being saved. Unlock it and try \
                         again.",
                    ));
                }
            };
            if sha256_bytes(&bytes) != doc.sha256 {
                return Err(ApiError::internal(format!(
                    "The stored copy of \"{}\" does not match its SHA-256, so the exhibit was \
                     not saved. Use \"Check this case\" in Settings.",
                    doc.original_name
                )));
            }
            let name = format!("D-{} {}", i + 1, safe_file_name(&doc.original_name));
            let rel = format!("{DOCUMENTS_DIR}/{name}");
            write_new(&docs_dir.join(&name), &bytes)
                .map_err(|e| ApiError::io("save a document copy", &e))?;
            companions.push(json!({
                "name": rel,
                "document_id": doc.id,
                "sha256": doc.sha256,
                "size_bytes": bytes.len(),
            }));
            sum_names.push((rel, ExportFileKind::Document));
            originals[i] = bytes;
            progress(
                core,
                ctx,
                ExportStage::Writing,
                3 + i as u64,
                steps,
                "Copying documents",
            );
        }
    }

    // Recordings' audio files, byte for byte, checked against their SHA-256 on the way out.
    let audio: Vec<&export_engine::RecordingExhibit> = extras
        .recordings
        .iter()
        .filter(|r| r.audio_file_in_exhibit.is_some())
        .collect();
    if !audio.is_empty() {
        fs::create_dir(dir.join("recordings"))
            .map_err(|e| ApiError::io("create the recordings folder", &e))?;
    }
    for r in audio {
        if ctx.cancelled() {
            return Err(no_files());
        }
        let Some(rel) = &r.audio_file_in_exhibit else {
            continue;
        };
        // Streamed from the vault (a recording can be several GB): never held in memory whole,
        // and the vault is not held while it copies. The reader checks the SHA-256 at the end;
        // the copy is hashed again on disk, and a partial or wrong copy is removed.
        let unreadable = || {
            ApiError::internal(format!(
                "The stored copy of the recording \"{}\" could not be read, so the exhibit \
                 was not saved. Use \"Check this case\" in Settings.",
                r.printed_title()
            ))
        };
        let mut reader =
            match core.with_vault(|open| Ok(open.vault.open_blob_reader(&r.recording.sha256))) {
                Ok(Ok(reader)) => reader,
                Ok(Err(_)) => return Err(unreadable()),
                Err(_) => {
                    return Err(ApiError::new(
                        ErrorCode::NoCaseOpen,
                        "The case locked while the exhibit was being saved. Unlock it and try \
                         again.",
                    ));
                }
            };
        let path = rel
            .split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| ApiError::io("save a recording's audio file", &e))?;
        let copied = std::io::copy(&mut reader, &mut file).and_then(|_| file.sync_all());
        drop(file);
        if let Err(e) = copied {
            let _ = fs::remove_file(&path);
            return Err(if e.kind() == std::io::ErrorKind::InvalidData {
                unreadable()
            } else {
                ApiError::io("save a recording's audio file", &e)
            });
        }
        match vault_core::hash::sha256_file(&path) {
            Ok((sha, _)) if sha == r.recording.sha256 => {}
            _ => {
                let _ = fs::remove_file(&path);
                return Err(ApiError::internal(format!(
                    "The stored copy of the recording \"{}\" does not match its SHA-256, so \
                     the exhibit was not saved. Use \"Check this case\" in Settings.",
                    r.printed_title()
                )));
            }
        }
        sum_names.push((rel.clone(), ExportFileKind::RecordingAudio));
    }

    // Copies with the page numbers the court uses, numbered on from the PDF's last page.
    let mut copies: Option<DocumentCopies> = None;
    if copies_wanted {
        if ctx.cancelled() {
            return Err(no_files());
        }
        progress(
            core,
            ctx,
            ExportStage::Writing,
            3 + doc_count,
            steps,
            "Adding page numbers to the document copies",
        );
        let list: Vec<DocumentOriginal<'_>> = extras
            .documents
            .iter()
            .zip(&originals)
            .map(|(document, bytes)| DocumentOriginal { document, bytes })
            .collect();
        let first = req.bates_start.saturating_add(u64::from(pdf.page_count));
        let mut made = make_document_copies(&list, req, first)?;
        for (copy, bytes) in made.copies.iter_mut().zip(&originals) {
            if bytes.is_empty() && copy.file_name.is_none() {
                copy.note = Some(
                    "There is no stored copy of the original file, so no copy with page numbers \
                     was made."
                        .into(),
                );
            }
        }
        export_engine::write_document_copies(dir, &made)
            .map_err(|e| ApiError::io("save the copies with page numbers", &io_of(e)))?;
        for copy in &made.copies {
            if let Some(name) = &copy.file_name {
                sum_names.push((
                    format!("{}/{name}", made.folder),
                    ExportFileKind::DocumentCopy,
                ));
            }
        }
        copies = Some(made);
    }

    // The list of events for Word and Excel.
    let mut chronology_files: Vec<Value> = Vec::new();
    if outputs.chronology_docx || outputs.chronology_xlsx {
        if ctx.cancelled() {
            return Err(no_files());
        }
        progress(
            core,
            ctx,
            ExportStage::Writing,
            steps - 1,
            steps,
            "Writing the list of events",
        );
        let rows = chronology_rows(input, extras, req, pdf, copies.as_ref(), &facts.annotations)?;
        let (docx_name, xlsx_name) = chronology_file_names(req);
        let mut files: Vec<(String, Vec<u8>, ExportFileKind)> = Vec::new();
        if outputs.chronology_docx {
            files.push((
                docx_name,
                write_chronology_docx(&rows, req)?,
                ExportFileKind::ChronologyDocx,
            ));
        }
        if outputs.chronology_xlsx {
            files.push((
                xlsx_name,
                write_chronology_xlsx(&rows, req)?,
                ExportFileKind::ChronologyXlsx,
            ));
        }
        for (name, bytes, kind) in files {
            write(Path::new(&name), &bytes)?;
            chronology_files.push(json!({
                "name": name,
                "sha256": sha256_bytes(&bytes),
                "size_bytes": bytes.len(),
                "rows": rows.len(),
                "private_notes_included": req.include_private_notes,
            }));
            sum_names.push((name, kind));
        }
    }

    let mut custody = exhibit_custody_json(input, extras, req, pdf)?;
    if let Value::Object(map) = &mut custody {
        map.insert("vault".into(), facts.vault_json.clone());
        map.insert("companion_files".into(), Value::Array(companions));
        map.insert("pdf_file_name".into(), json!(pdf_name));
        map.insert("case_id".into(), json!(facts.case_id));
        if let Some(copies) = &copies {
            map.insert("document_copies".into(), document_copies_json(copies, req));
        }
        if !chronology_files.is_empty() {
            map.insert("chronology_files".into(), Value::Array(chronology_files));
        }
    }
    let mut custody_bytes = serde_json::to_vec_pretty(&custody)
        .map_err(|_| ApiError::internal("The custody record could not be written."))?;
    custody_bytes.push(b'\n');
    write(Path::new(CUSTODY_FILE), &custody_bytes)?;
    progress(core, ctx, ExportStage::Writing, steps, steps, "");

    // Hash what is on disk, so the sums describe the files a court receives.
    let total = sum_names.len() as u64;
    progress(core, ctx, ExportStage::Hashing, 0, total, "");
    let mut sums = String::new();
    let mut files = Vec::new();
    for (i, (name, kind)) in sum_names.iter().enumerate() {
        // Names in SHA256SUMS and the custody record use "/" on every system; the path shown
        // to her uses this system's separator (so Windows shows "documents\D-1 ...").
        let path = name
            .split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part));
        let hashed = hash_file(&path, name.as_str())
            .map_err(|e| ApiError::io("check the saved files", &e))?;
        sums.push_str(&format!("{}  {name}\n", hashed.sha256));
        files.push(ExportedFile {
            path: path_string(&path),
            kind: *kind,
            sha256: hashed.sha256,
            size_bytes: hashed.size_bytes,
        });
        progress(core, ctx, ExportStage::Hashing, i as u64 + 1, total, "");
    }
    write(Path::new(SUMS_FILE), sums.as_bytes())?;
    files.push(ExportedFile {
        path: path_string(&dir.join(SUMS_FILE)),
        kind: ExportFileKind::Checksums,
        sha256: sha256_bytes(sums.as_bytes()),
        size_bytes: sums.len() as u64,
    });
    if files.first().is_none_or(|f| f.sha256 != pdf.sha256) {
        return Err(ApiError::internal(
            "The PDF on disk does not match the PDF that was made. The exhibit was not kept; \
             please try again.",
        ));
    }
    Ok(ExportResult {
        out_dir: path_string(dir),
        files,
        bates_first: pdf.bates_first.clone(),
        bates_last: pdf.bates_last.clone(),
        page_count: pdf.page_count,
        pdf_sha256: pdf.sha256.clone(),
    })
}

/// An export-engine error as an I/O error, for [`ApiError::io`]'s plain words.
fn io_of(e: export_engine::ExportError) -> std::io::Error {
    match e {
        export_engine::ExportError::Io(io) => io,
        other => std::io::Error::other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_plain() {
        assert!(check_label("A").is_ok());
        assert!(check_label("12-b").is_ok());
        assert!(check_label("").is_err());
        assert!(check_label("../x").is_err());
        assert!(check_label("A B").is_err());
    }
}
