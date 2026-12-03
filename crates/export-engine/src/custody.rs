//! The companion `chain-of-custody.json`.

use std::sync::LazyLock;

use serde_json::{Value, json};
use vault_core::hash::sha256_bytes;
use vault_core::model::Sha256Hex;

use crate::exhibit::{ExhibitExtras, clean_tags, effective_input, packet_lookup};
use crate::view::{self, People};
use crate::world::{EMOJI_FAMILY, EMOJI_FONT};
use crate::{ExportRequest, RenderedPdf, Result, TranscriptInput};

/// Format tag written into every chain-of-custody file.
pub const CUSTODY_FORMAT: &str = "ios-evidence-vault/chain-of-custody";

/// Version of the chain-of-custody layout. Version 2 added unsent / Recently Deleted facts per
/// message, the packet, documents and the bundled fonts; version 3 added the machine
/// transcripts of voice notes (`transcripts`, `counts.transcripts` and each attachment's
/// `transcript_in_pdf`); version 4 added recorded conversations (`recordings`,
/// `counts.recordings`; never a voice fingerprint). Every earlier field is unchanged.
pub const CUSTODY_FORMAT_VERSION: u32 = 4;

/// SHA-256 of the bundled emoji font, computed once.
static EMOJI_FONT_SHA256: LazyLock<Sha256Hex> = LazyLock::new(|| sha256_bytes(EMOJI_FONT));

/// Builds the chain-of-custody record for one exported PDF: the extraction records (with
/// every source file hash), the SHA-256 of every attachment, the PDF's own SHA-256, page
/// count and Bates range, the page each message starts on, and the export parameters.
///
/// This is [`exhibit_custody_json`] with no packet and no documents.
pub fn chain_of_custody_json(
    input: &TranscriptInput,
    req: &ExportRequest,
    pdf: &RenderedPdf,
) -> Value {
    custody(input, &ExhibitExtras::default(), req, pdf)
}

/// The chain-of-custody record of an exhibit made with
/// [`render_exhibit_pdf`](crate::render_exhibit_pdf): everything
/// [`chain_of_custody_json`] writes (for a packet, about the packet's messages only), plus
/// each message's packet role, tags and the gaps around it, the packet rule, and every
/// document listed (name, kind, SHA-256, size, date and its source).
///
/// Pass the same `input` and `extras` the PDF was made from; a packet that does not fit the
/// input is the same [`ExportError::InvalidRequest`](crate::ExportError::InvalidRequest) the
/// PDF would have given.
pub fn exhibit_custody_json(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: &RenderedPdf,
) -> Result<Value> {
    let effective = effective_input(input, extras)?;
    Ok(custody(effective.as_ref(), extras, req, pdf))
}

/// `input` is the transcript as laid out (already cut to the packet).
fn custody(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: &RenderedPdf,
) -> Value {
    let packet = packet_lookup(extras);
    let order = view::sorted_order(&input.messages);
    let refs = view::attachment_refs(input, &order);
    let people = People::new(input);

    let attachments: Vec<Value> = refs
        .iter()
        .map(|(ai, reference)| {
            let a = &input.attachments[*ai];
            let outcome = pdf.attachments.iter().find(|o| o.guid == a.guid);
            json!({
                "reference": reference,
                "guid": a.guid,
                "message_guid": a.message_guid,
                "transfer_name": a.transfer_name,
                "device_path": a.device_path,
                "mime_type": a.mime_type,
                "uti": a.uti,
                "size_bytes": a.size_bytes,
                "sha256": a.sha256,
                "rendition_sha256": a.rendition.as_ref().map(|r| &r.sha256),
                "rendition_mime_type": a.rendition.as_ref().map(|r| &r.mime_type),
                "missing_from_source": a.missing,
                "vault_problem": input.attachment_problems.get(&a.guid),
                "image_shown_in_pdf": outcome.is_some_and(|o| o.image_shown),
                "shown_sha256": outcome.and_then(|o| o.shown_sha256.clone()),
                "status_in_pdf": outcome.map(|o| o.status.clone()),
                "transcript_in_pdf": a
                    .sha256
                    .as_ref()
                    .is_some_and(|s| input.transcripts.contains_key(s)),
            })
        })
        .collect();

    // One entry per transcribed recording in the exhibit, in attachment reference order.
    let mut transcript_seen = std::collections::BTreeSet::new();
    let transcripts: Vec<Value> = refs
        .iter()
        .filter_map(|(ai, _)| {
            let sha = input.attachments[*ai].sha256.as_ref()?;
            let t = input.transcripts.get(sha)?;
            if !transcript_seen.insert(sha.clone()) {
                return None;
            }
            Some(json!({
                "attachment_sha256": sha,
                "model_id": t.model_id,
                "engine": t.engine,
                "language": t.language,
                "duration_ms": t.duration_ms,
                "created_utc": t.created_utc,
                "text": t.text,
                "incomplete": t.incomplete,
                "content_sha256": t.content_sha256(),
                "notice": t.notice(),
                "exhibit_line": crate::TRANSCRIPT_EXHIBIT_LINE,
            }))
        })
        .collect();

    let messages: Vec<Value> = order
        .iter()
        .enumerate()
        .map(|(pos, &mi)| {
            let m = &input.messages[mi];
            let pm = packet.get(m.guid.as_str());
            json!({
                "ref": format!("M-{:05}", pos + 1),
                "guid": m.guid,
                "source_rowid": m.source_rowid,
                "chat_guid": m.chat_guid,
                "sender": people.label(if m.is_from_me { None } else { m.sender.as_deref() }),
                "sent_utc": m.sent_utc,
                "bates": pdf.message_bates.get(&m.guid),
                "edited_utc": m.edited_utc,
                "unsent": m.unsent,
                "unsent_parts": m.unsent_parts,
                "unsent_utc": m.unsent_utc,
                "recently_deleted": m.recently_deleted,
                "deleted_utc": m.deleted_utc,
                "packet_role": pm.map(|p| p.role.as_str()),
                "tags": pm.map(|p| clean_tags(&p.tags)),
                "omitted_before": pm.map(|p| p.omitted_before),
                "omitted_after": pm.map(|p| p.omitted_after),
            })
        })
        .collect();

    let documents: Vec<Value> = extras
        .documents
        .iter()
        .enumerate()
        .map(|(i, d)| {
            json!({
                "reference": view::document_reference(i),
                "id": d.id,
                "original_name": d.original_name,
                "original_path": d.original_path,
                "title": d.title,
                "kind": view::document_kind_words(&d.kind),
                "kind_raw": d.kind,
                "mime_type": d.mime_type,
                "sha256": d.sha256,
                "size_bytes": d.size_bytes,
                "page_count": d.page_count,
                "document_date_utc": d.document_date_utc,
                "date_source": d.date_source,
                "date_in_words": view::document_date_line(d, req.timezone),
                "text_method": d.text_method,
                "email": d.email,
                "notes": d.notes,
            })
        })
        .collect();

    let packet_json = extras.packet.as_ref().map(|p| {
        let count = |role| p.messages.iter().filter(|pm| pm.role == role).count();
        json!({
            "context_messages": p.context_messages,
            "rule": format!(
                "selected messages with up to {n} message(s) before and {n} after each, \
                 from the same conversation",
                n = p.context_messages
            ),
            "selected_by_tags": clean_tags(&p.selected_by_tags),
            "selected": count(crate::PacketRole::Selected),
            "context": count(crate::PacketRole::Context),
            "omitted_total": p
                .messages
                .iter()
                .map(|pm| pm.omitted_before.saturating_add(pm.omitted_after))
                .fold(0u64, u64::saturating_add),
        })
    });

    let first = order.first().map(|&i| input.messages[i].sent_utc);
    let last = order.last().map(|&i| input.messages[i].sent_utc);
    let missing = input.attachments.iter().filter(|a| a.missing).count();

    json!({
        "format": CUSTODY_FORMAT,
        "format_version": CUSTODY_FORMAT_VERSION,
        "case_name": req.case_name,
        "exhibit_label": req.exhibit_label,
        "title": req.title,
        "pdf": {
            "sha256": pdf.sha256,
            "size_bytes": pdf.bytes.len(),
            "page_count": pdf.page_count,
            "bates_first": pdf.bates_first,
            "bates_last": pdf.bates_last,
        },
        "export": {
            "tool_name": req.tool_name,
            "tool_version": req.tool_version,
            "engine": format!("export-engine {}", crate::ENGINE_VERSION),
            "exported_at_utc": req.exported_at_utc,
            "timezone": req.timezone.name(),
            "bates_prefix": req.bates_prefix,
            "bates_start": req.bates_start,
            "bates_digits": req.bates_digits,
            "include_image_appendix": req.include_image_appendix,
            "owner_label": input.owner_label,
            "owner_handle": input.owner_handle,
            "context_note": req.context_note,
            "selection": req.export_selection,
            "extra_font_count": req.extra_fonts.len(),
            "extra_font_sha256": req.extra_fonts.iter().map(|f| sha256_bytes(f)).collect::<Vec<_>>(),
            "bundled_fonts": [
                {
                    "family": EMOJI_FAMILY,
                    "use": "emoji in message text (monochrome)",
                    "file": "NotoEmoji[wght].ttf",
                    "version": "3.002",
                    "license": "SIL Open Font License 1.1",
                    "sha256": &*EMOJI_FONT_SHA256,
                },
                {
                    "family": "Libertinus Serif, New Computer Modern, DejaVu Sans Mono",
                    "use": "text",
                    "file": "typst-assets 0.15.1",
                },
            ],
        },
        "extraction_records": input.records,
        "counts": {
            "messages": input.messages.len(),
            "attachments": input.attachments.len(),
            "attachments_missing_from_source": missing,
            "images_shown": pdf.attachments.iter().filter(|o| o.image_shown).count(),
            "messages_with_unshown_characters": pdf.messages_with_unshown_characters,
            "chats": input.chats.len(),
            "messages_unsent": input.messages.iter().filter(|m| m.unsent || m.unsent_parts > 0).count(),
            "messages_recently_deleted": input.messages.iter().filter(|m| m.recently_deleted).count(),
            "documents": extras.documents.len(),
            "transcripts": transcripts.len(),
            "recordings": extras.recordings.len(),
        },
        "date_range": {
            "first_message_utc": first,
            "last_message_utc": last,
        },
        "chats": input.chats,
        "attachments": attachments,
        "messages": messages,
        "packet": packet_json,
        "documents": documents,
        "transcripts": transcripts,
        "recordings": extras.recordings.iter().map(crate::recording_custody_json).collect::<Vec<_>>(),
    })
}
