//! One-row-per-message CSV for e-discovery review.

use std::collections::HashMap;
use std::io::Write;

use crate::exhibit::{ExhibitExtras, clean_tags, effective_input, packet_lookup};
use crate::view::{self, People, fmt_local, fmt_utc, service_name};
use crate::{ExportRequest, RenderedPdf, Result, TranscriptInput};

/// Column names of [`write_csv`], in order (the Phase 1 layout, unchanged).
pub const CSV_HEADER: [&str; 15] = [
    "bates_page",
    "local_time",
    "utc_time",
    "sender_name",
    "raw_handle",
    "direction",
    "service",
    "text",
    "edited",
    "unsent",
    "attachments",
    "chat_guid",
    "message_ref",
    "message_guid",
    "source_rowid",
];

/// Column names of [`write_exhibit_csv`], in order: [`CSV_HEADER`] plus three Phase 2
/// columns at the end (so readers that pick columns by position keep working): `deleted`
/// (Recently Deleted and its time), and for a packet `packet_role` (`selected` / `context`)
/// and `tags`.
pub const EXHIBIT_CSV_HEADER: [&str; 18] = [
    "bates_page",
    "local_time",
    "utc_time",
    "sender_name",
    "raw_handle",
    "direction",
    "service",
    "text",
    "edited",
    "unsent",
    "attachments",
    "chat_guid",
    "message_ref",
    "message_guid",
    "source_rowid",
    "deleted",
    "packet_role",
    "tags",
];

/// Spreadsheet programs run a cell that starts with one of these as a formula. Message
/// text comes from other people, so such cells get a leading apostrophe (the usual
/// spreadsheet text marker). The PDF and chain-of-custody JSON keep the text untouched.
fn neutralize(cell: &str) -> String {
    match cell.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{cell}"),
        _ => cell.to_string(),
    }
}

/// Writes one row per message, in transcript order, with a header row.
///
/// `bates_page` is the Bates label of the page the message starts on when `pdf` is given
/// (blank otherwise). Times use the request's time zone (with abbreviation) and UTC.
/// Fields are quoted as CSV requires; cells that a spreadsheet would treat as a formula
/// get a leading apostrophe (see the crate docs).
/// The `unsent` column carries the unsend time when the source records it, e.g.
/// `yes (2025-03-07 01:33:00 UTC)`.
pub fn write_csv<W: Write>(
    input: &TranscriptInput,
    req: &ExportRequest,
    pdf: Option<&RenderedPdf>,
    out: W,
) -> Result<()> {
    write_rows(input, &ExhibitExtras::default(), req, pdf, out, false)
}

/// Like [`write_csv`] with the [`EXHIBIT_CSV_HEADER`] columns, for an exhibit made with
/// [`render_exhibit_pdf`](crate::render_exhibit_pdf): a packet's rows are its messages only,
/// with their role and tags, and every row says whether the message came from Recently
/// Deleted. Documents are not rows (they are in the custody JSON).
pub fn write_exhibit_csv<W: Write>(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: Option<&RenderedPdf>,
    out: W,
) -> Result<()> {
    write_rows(input, extras, req, pdf, out, true)
}

/// Writes the rows; `extended` adds the [`EXHIBIT_CSV_HEADER`] columns.
fn write_rows<W: Write>(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: Option<&RenderedPdf>,
    out: W,
    extended: bool,
) -> Result<()> {
    let effective = effective_input(input, extras)?;
    let input = effective.as_ref();
    let packet = packet_lookup(extras);
    let tz = req.timezone;
    let order = view::sorted_order(&input.messages);
    let refs = view::attachment_refs(input, &order);
    let people = People::new(input);
    let ref_of: HashMap<usize, &str> = refs.iter().map(|(i, r)| (*i, r.as_str())).collect();
    let by_guid: HashMap<&str, usize> = input
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| (a.guid.as_str(), i))
        .collect();

    let mut writer = csv::WriterBuilder::new()
        .quote_style(csv::QuoteStyle::Necessary)
        .from_writer(out);
    let header: &[&str] = if extended {
        &EXHIBIT_CSV_HEADER
    } else {
        &CSV_HEADER
    };
    writer.write_record(header)?;

    for (pos, &mi) in order.iter().enumerate() {
        let m = &input.messages[mi];
        let (name, handle) = people.sender(m.sender.as_deref(), m.is_from_me);
        let bates = pdf
            .and_then(|p| p.message_bates.get(&m.guid))
            .cloned()
            .unwrap_or_default();
        let edited = match (m.edited_utc, m.edit_history.len()) {
            (Some(t), n) => format!("{} ({n} earlier version(s))", fmt_utc(t)),
            (None, 0) => String::new(),
            (None, n) => format!("yes ({n} earlier version(s))"),
        };
        let unsent_at = m
            .unsent_utc
            .map(|t| format!(" ({})", fmt_utc(t)))
            .unwrap_or_default();
        let unsent = if m.unsent {
            format!("yes{unsent_at}")
        } else if m.unsent_parts > 0 {
            format!("{} part(s){unsent_at}", m.unsent_parts)
        } else {
            String::new()
        };
        let deleted = match (m.recently_deleted, m.deleted_utc) {
            (true, Some(t)) => format!("recently deleted ({})", fmt_utc(t)),
            (true, None) => "recently deleted".to_string(),
            (false, _) => String::new(),
        };
        let pm = packet.get(m.guid.as_str());
        let attachments: Vec<String> = m
            .attachment_guids
            .iter()
            .map(|guid| match by_guid.get(guid.as_str()) {
                Some(&ai) => {
                    let a = &input.attachments[ai];
                    let reference = ref_of.get(&ai).copied().unwrap_or("");
                    let name = a.transfer_name.as_deref().unwrap_or("(no file name)");
                    let state = if a.missing {
                        "file not in source".to_string()
                    } else {
                        match &a.sha256 {
                            Some(h) => format!("sha256 {h}"),
                            None => "not extracted".to_string(),
                        }
                    };
                    format!("{reference} {name} [{state}]")
                }
                None => format!("attachment {guid} [record not in export]"),
            })
            .collect();

        let mut record = vec![
            bates,
            fmt_local(m.sent_utc, tz),
            fmt_utc(m.sent_utc),
            neutralize(&name),
            neutralize(handle.as_deref().unwrap_or("")),
            if m.is_from_me { "sent" } else { "received" }.to_string(),
            service_name(&m.service),
            neutralize(m.text.as_deref().unwrap_or("")),
            edited,
            unsent,
            neutralize(&attachments.join("; ")),
            m.chat_guid.clone().unwrap_or_default(),
            format!("M-{:05}", pos + 1),
            m.guid.clone(),
            m.source_rowid.to_string(),
            deleted,
            pm.map(|p| p.role.as_str().to_string()).unwrap_or_default(),
            neutralize(
                &pm.map(|p| clean_tags(&p.tags).join("; "))
                    .unwrap_or_default(),
            ),
        ];
        record.truncate(header.len());
        writer.write_record(&record)?;
    }
    writer.flush()?;
    Ok(())
}
