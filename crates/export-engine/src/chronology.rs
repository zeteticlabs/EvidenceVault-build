//! The exhibit's chronology for the attorney: one row per selected message and per included
//! document, in time order, as a Word table (`Exhibit A chronology.docx`) and a spreadsheet
//! (`Exhibit A chronology.xlsx`).
//!
//! Only the *selected* messages of a packet are listed (not the ±N context around them); with
//! no packet, every message of the exhibit is. Private notes are left out unless
//! [`ExportRequest::include_private_notes`] is set.

use std::collections::BTreeMap;
use std::io::Cursor;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use docx_rs::{
    BreakType, Docx, PageMargin, PageOrientationType, Paragraph, Run, RunFonts, Shading, Table,
    TableCell, TableRow, VAlignType, WidthType,
};
use rust_xlsxwriter::{Color, Format, FormatAlign, Workbook};
use vault_core::model::{DateSource, Document};

use crate::doc_copies::DocumentCopies;
use crate::exhibit::{ExhibitExtras, clean_tags, effective_input, packet_lookup};
use crate::view::{self, People, date_source_words, document_kind_words, service_name};
use crate::{ExportError, ExportRequest, PacketRole, RenderedPdf, Result, TranscriptInput};

/// Tags and private notes kept in the vault, by item ID (message GUID or document id).
#[derive(Clone, Debug, Default)]
pub struct ItemAnnotations {
    /// Tags on each item (added to a packet message's own tags).
    pub tags: BTreeMap<String, Vec<String>>,
    /// The user's private notes on each item. Only used with
    /// [`ExportRequest::include_private_notes`].
    pub private_notes: BTreeMap<String, Vec<String>>,
}

/// One line of the chronology.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChronologyRow {
    /// The moment the row is sorted by; `None` for a document without a date.
    pub at_utc: Option<DateTime<Utc>>,
    /// Local calendar date in the exhibit's time zone (`None`: no date).
    pub date: Option<NaiveDate>,
    /// Local date and time, for the spreadsheet (`None` when there is no time of day).
    pub local: Option<NaiveDateTime>,
    /// Time with zone, e.g. `2:14:05 PM PST`, or words when there is none.
    pub time: String,
    pub from: String,
    pub to: String,
    /// `iMessage`, `SMS`, ... or `Document`.
    pub service: String,
    /// The full message text; for a document its title, kind and where its date came from.
    pub what: String,
    /// Tags, joined with `; `.
    pub tags: String,
    /// Private notes, only with `include_private_notes`.
    pub private_note: Option<String>,
    /// Bates page (or range, for a stamped document copy).
    pub bates: String,
    /// Message GUID or document id.
    pub item_id: String,
}

/// `(docx, xlsx)` file names: `Exhibit A chronology.docx`, `Exhibit A chronology.xlsx`.
pub fn chronology_file_names(req: &ExportRequest) -> (String, String) {
    let base = format!("Exhibit {} chronology", req.exhibit_label);
    (format!("{base}.docx"), format!("{base}.xlsx"))
}

/// Builds the chronology rows of an exhibit: its selected messages (Bates page from `pdf`)
/// and its documents (Bates range from `copies`, when stamped), oldest first; undated
/// documents last.
///
/// Pass the same `input`, `extras` and `req` the PDF was made from.
pub fn chronology_rows(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    pdf: &RenderedPdf,
    copies: Option<&DocumentCopies>,
    notes: &ItemAnnotations,
) -> Result<Vec<ChronologyRow>> {
    let effective = effective_input(input, extras)?;
    let input = effective.as_ref();
    let packet = packet_lookup(extras);
    let people = People::new(input);
    let tz = req.timezone;
    let chats: BTreeMap<&str, _> = input.chats.iter().map(|c| (c.guid.as_str(), c)).collect();
    let attachments: BTreeMap<&str, _> = input
        .attachments
        .iter()
        .map(|a| (a.guid.as_str(), a))
        .collect();

    let tags_for = |id: &str, own: &[String]| -> String {
        let mut all: Vec<String> = own.to_vec();
        if let Some(more) = notes.tags.get(id) {
            all.extend(more.iter().cloned());
        }
        clean_tags(&all).join("; ")
    };
    let note_for = |id: &str| -> Option<String> {
        req.include_private_notes.then(|| {
            notes
                .private_notes
                .get(id)
                .map(|n| {
                    n.iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default()
        })
    };

    let mut rows = Vec::new();
    for mi in view::sorted_order(&input.messages) {
        let m = &input.messages[mi];
        let pm = packet.get(m.guid.as_str());
        if extras.packet.is_some() && pm.is_none_or(|p| p.role != PacketRole::Selected) {
            continue;
        }
        let from = people.label(if m.is_from_me {
            None
        } else {
            m.sender.as_deref()
        });
        let to = {
            let mut names: Vec<String> = Vec::new();
            if !m.is_from_me {
                names.push(people.label(None));
            }
            if let Some(chat) = m.chat_guid.as_deref().and_then(|g| chats.get(g)) {
                for p in &chat.participants {
                    if m.is_from_me || m.sender.as_deref() != Some(p.as_str()) {
                        names.push(people.label(Some(p)));
                    }
                }
            }
            names.join("; ")
        };
        let mut what: Vec<String> = Vec::new();
        if let Some(s) = m.subject.as_deref().filter(|s| !s.trim().is_empty()) {
            what.push(format!("Subject: {s}"));
        }
        if let Some(t) = m.text.as_deref().filter(|t| !t.trim().is_empty()) {
            what.push(t.to_string());
        }
        for g in &m.attachment_guids {
            let att = attachments.get(g.as_str());
            let name = att
                .and_then(|a| a.transfer_name.clone())
                .unwrap_or_else(|| "file".to_string());
            what.push(format!("[Attachment: {name}]"));
            // A voice note's words, marked as machine-made so nobody takes them for typed text.
            if let Some(t) = att
                .and_then(|a| a.sha256.as_ref())
                .and_then(|s| input.transcripts.get(s))
                .filter(|t| !t.text.trim().is_empty())
            {
                what.push(format!(
                    "[{}] {}",
                    crate::TRANSCRIPT_EXHIBIT_LINE.trim_end_matches('.'),
                    t.text.trim()
                ));
            }
        }
        if m.unsent || m.unsent_parts > 0 {
            what.push("[Unsent by the sender]".into());
        }
        if m.recently_deleted {
            what.push("[Deleted on the device; recovered from Recently Deleted]".into());
        }
        if m.edited_utc.is_some() {
            what.push("[Edited]".into());
        }
        let local = m.sent_utc.with_timezone(&tz);
        rows.push(ChronologyRow {
            at_utc: Some(m.sent_utc),
            date: Some(local.date_naive()),
            local: Some(local.naive_local()),
            time: local.format("%-I:%M:%S %p %Z").to_string(),
            from,
            to,
            service: service_name(&m.service),
            what: what.join("\n"),
            tags: tags_for(&m.guid, pm.map(|p| p.tags.as_slice()).unwrap_or(&[])),
            private_note: note_for(&m.guid),
            bates: pdf.message_bates.get(&m.guid).cloned().unwrap_or_default(),
            item_id: m.guid.clone(),
        });
    }

    for (i, d) in extras.documents.iter().enumerate() {
        rows.push(document_row(
            i,
            d,
            req,
            copies,
            tags_for(&d.id, &[]),
            note_for(&d.id),
        ));
    }

    // Stable: messages keep their transcript order among equal times.
    // One row per recorded conversation, at its shown time (hers when she set one).
    for (i, r) in extras.recordings.iter().enumerate() {
        let at = r.recording.shown_utc();
        let local = at.map(|t| t.with_timezone(&tz));
        let (what, time_words) = crate::recording_chronology_text(r, tz);
        rows.push(ChronologyRow {
            at_utc: at,
            date: local.map(|l| l.date_naive()),
            local: local.map(|l| l.naive_local()),
            time: time_words,
            from: String::new(),
            to: String::new(),
            service: "Recorded conversation".into(),
            what,
            tags: tags_for(&r.recording.id, &[]),
            private_note: note_for(&r.recording.id),
            bates: format!("R-{}", i + 1),
            item_id: r.recording.id.clone(),
        });
    }
    rows.sort_by_key(|r| (r.at_utc.is_none(), r.at_utc));
    Ok(rows)
}

fn document_row(
    index: usize,
    d: &Document,
    req: &ExportRequest,
    copies: Option<&DocumentCopies>,
    tags: String,
    private_note: Option<String>,
) -> ChronologyRow {
    let tz = req.timezone;
    let calendar_only = d.date_source == Some(DateSource::DetectedInText);
    let local = d.document_date_utc.map(|t| t.with_timezone(&tz));
    let date_words = match (&d.date_source, d.document_date_utc) {
        (_, None) => "no date found in the document".to_string(),
        (Some(s), Some(_)) => format!("date {}", date_source_words(s)),
        (None, Some(_)) => "source of the date not recorded".to_string(),
    };
    let (from, to) = match &d.email {
        Some(e) => (e.from.clone().unwrap_or_default(), e.to.join("; ")),
        None => (String::new(), String::new()),
    };
    let bates = copies
        .and_then(|c| c.copies.iter().find(|c| c.document_id == d.id))
        .filter(|c| c.is_stamped())
        .and_then(|c| match (&c.bates_first, &c.bates_last) {
            (Some(a), Some(b)) if a == b => Some(a.clone()),
            (Some(a), Some(b)) => Some(format!("{a} to {b}")),
            _ => None,
        })
        .unwrap_or_default();
    ChronologyRow {
        at_utc: d.document_date_utc,
        date: local.map(|l| l.date_naive()),
        local: if calendar_only {
            None
        } else {
            local.map(|l| l.naive_local())
        },
        time: match local {
            None => "No date".to_string(),
            Some(_) if calendar_only => "No time of day".to_string(),
            Some(l) => l.format("%-I:%M:%S %p %Z").to_string(),
        },
        from,
        to,
        service: "Document".to_string(),
        what: format!(
            "{} ({}, {}; {}; {})",
            d.title,
            view::document_reference(index),
            document_kind_words(&d.kind),
            d.original_name,
            date_words
        ),
        tags,
        private_note,
        bates,
        item_id: d.id.clone(),
    }
}

/// Column headings, in order; the private-note column only when it is included.
fn headings(req: &ExportRequest) -> Vec<&'static str> {
    let mut h = vec![
        "Date",
        "Time (with zone)",
        "From",
        "To",
        "Service",
        "What it says",
        "Tags",
    ];
    if req.include_private_notes {
        h.push("Private note");
    }
    h.extend(["Bates page", "Item ID"]);
    h
}

/// The text cells of a row after the date, in heading order.
fn cells(row: &ChronologyRow, req: &ExportRequest) -> Vec<String> {
    let mut c = vec![
        row.time.clone(),
        row.from.clone(),
        row.to.clone(),
        row.service.clone(),
        row.what.clone(),
        row.tags.clone(),
    ];
    if req.include_private_notes {
        c.push(row.private_note.clone().unwrap_or_default());
    }
    c.extend([row.bates.clone(), row.item_id.clone()]);
    c.into_iter().map(|s| xml_safe(&s)).collect()
}

/// Drops characters XML 1.0 cannot carry (control characters other than tab and newline).
fn xml_safe(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect()
}

/// Excel holds at most 32,767 characters in a cell; text is cut a little below that.
const XLSX_CELL_MAX: usize = 32_000;

/// `text` cut to fit an Excel cell (counted in UTF-16 units, as Excel counts), ending with a
/// pointer to where the full text is. The Word chronology keeps the full text.
fn xlsx_cell<'a>(text: &'a str, bates: &str) -> std::borrow::Cow<'a, str> {
    if text.encode_utf16().count() <= XLSX_CELL_MAX {
        return std::borrow::Cow::Borrowed(text);
    }
    let tail = if bates.trim().is_empty() {
        " … [text continues; see the exhibit PDF and the Word chronology]".to_string()
    } else {
        format!(" … [text continues; see Bates {bates} in the exhibit PDF]")
    };
    let budget = XLSX_CELL_MAX.saturating_sub(tail.encode_utf16().count());
    let mut used = 0;
    let mut out = String::with_capacity(budget + tail.len());
    for c in text.chars() {
        used += c.len_utf16();
        if used > budget {
            break;
        }
        out.push(c);
    }
    out.push_str(&tail);
    std::borrow::Cow::Owned(out)
}

fn xlsx_err(e: rust_xlsxwriter::XlsxError) -> ExportError {
    ExportError::Chronology(e.to_string())
}

/// The chronology as an Excel workbook: one sheet, frozen bold header row with a filter,
/// wrapped text, set column widths, real Excel dates in the Date column, landscape printing.
pub fn write_chronology_xlsx(rows: &[ChronologyRow], req: &ExportRequest) -> Result<Vec<u8>> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Chronology").map_err(xlsx_err)?;
    let head = Format::new()
        .set_bold()
        .set_text_wrap()
        .set_align(FormatAlign::Top)
        .set_background_color(Color::RGB(0xE8_EC_F2));
    let wrap = Format::new().set_text_wrap().set_align(FormatAlign::Top);
    let date = Format::new()
        .set_num_format("yyyy-mm-dd")
        .set_align(FormatAlign::Top)
        .set_align(FormatAlign::Left);

    let heads = headings(req);
    let widths: Vec<f64> = heads
        .iter()
        .map(|h| match *h {
            "Date" => 12.0,
            "Time (with zone)" => 16.0,
            "From" | "To" => 26.0,
            "Service" => 11.0,
            "What it says" => 70.0,
            "Tags" => 22.0,
            "Private note" => 32.0,
            "Bates page" => 16.0,
            _ => 40.0,
        })
        .collect();
    for (col, (h, w)) in heads.iter().zip(&widths).enumerate() {
        let col =
            u16::try_from(col).map_err(|_| ExportError::Chronology("too many columns".into()))?;
        ws.set_column_width(col, *w).map_err(xlsx_err)?;
        ws.write_string_with_format(0, col, *h, &head)
            .map_err(xlsx_err)?;
    }
    for (i, row) in rows.iter().enumerate() {
        let r =
            u32::try_from(i + 1).map_err(|_| ExportError::Chronology("too many rows".into()))?;
        match row.date {
            Some(d) => {
                ws.write_datetime_with_format(r, 0, d, &date)
                    .map_err(xlsx_err)?;
            }
            None => {
                ws.write_string_with_format(r, 0, "No date", &wrap)
                    .map_err(xlsx_err)?;
            }
        }
        for (c, text) in cells(row, req).iter().enumerate() {
            let c = u16::try_from(c + 1)
                .map_err(|_| ExportError::Chronology("too many columns".into()))?;
            ws.write_string_with_format(r, c, xlsx_cell(text, &row.bates).as_ref(), &wrap)
                .map_err(xlsx_err)?;
        }
    }
    let last_col = u16::try_from(heads.len().saturating_sub(1))
        .map_err(|_| ExportError::Chronology("too many columns".into()))?;
    let last_row =
        u32::try_from(rows.len()).map_err(|_| ExportError::Chronology("too many rows".into()))?;
    ws.set_freeze_panes(1, 0).map_err(xlsx_err)?;
    ws.autofilter(0, 0, last_row, last_col).map_err(xlsx_err)?;
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);
    ws.set_repeat_rows(0, 0).map_err(xlsx_err)?;
    wb.save_to_buffer().map_err(xlsx_err)
}

/// Text of a Word table cell, keeping line breaks.
fn cell_paragraph(text: &str, bold: bool, size: usize) -> Paragraph {
    let mut run = Run::new().size(size);
    if bold {
        run = run.bold();
    }
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            run = run.add_break(BreakType::TextWrapping);
        }
        run = run.add_text(line);
    }
    Paragraph::new().add_run(run)
}

/// The chronology as a Word document: US Letter landscape, a heading, and one table with a
/// shaded header row.
pub fn write_chronology_docx(rows: &[ChronologyRow], req: &ExportRequest) -> Result<Vec<u8>> {
    const SIZE: usize = 17; // half-points: 8.5 pt
    let heads = headings(req);
    // Twips across 10 inches (Letter landscape less 0.5 in margins).
    let widths: Vec<usize> = heads
        .iter()
        .map(|h| match *h {
            "Date" => 1200,
            "Time (with zone)" => 1250,
            "From" | "To" => 1500,
            "Service" => 800,
            "What it says" => {
                if req.include_private_notes {
                    3100
                } else {
                    4450
                }
            }
            "Tags" => 1250,
            "Private note" => 1350,
            "Bates page" => 1100,
            _ => 1350,
        })
        .collect();

    let cell = |text: &str, width: usize, bold: bool| {
        TableCell::new()
            .width(width, WidthType::Dxa)
            .vertical_align(VAlignType::Top)
            .add_paragraph(cell_paragraph(text, bold, SIZE))
    };
    let mut table_rows = vec![TableRow::new(
        heads
            .iter()
            .zip(&widths)
            .map(|(h, w)| cell(h, *w, true).shading(Shading::new().fill("E8ECF2")))
            .collect(),
    )];
    for row in rows {
        let mut texts = vec![
            row.date
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "No date".to_string()),
        ];
        texts.extend(cells(row, req));
        table_rows.push(
            TableRow::new(
                texts
                    .iter()
                    .zip(&widths)
                    .map(|(t, w)| cell(t, *w, false))
                    .collect(),
            )
            .cant_split(),
        );
    }
    let table = Table::new(table_rows)
        .set_grid(widths.clone())
        .width(widths.iter().sum(), WidthType::Dxa);

    let title = format!("Chronology, Exhibit {}", req.exhibit_label);
    let mut intro = format!(
        "{}. Times are shown in {}. Selected messages and the documents of the exhibit, \
         oldest first; the Bates page is where each item appears in the exhibit.",
        xml_safe(req.case_name.trim()),
        req.timezone.name()
    );
    if !req.include_private_notes {
        intro.push_str(" Private notes are not included.");
    }
    let docx = Docx::new()
        .page_size(15840, 12240)
        .page_orient(PageOrientationType::Landscape)
        .page_margin(PageMargin {
            top: 720,
            left: 720,
            bottom: 720,
            right: 720,
            header: 360,
            footer: 360,
            gutter: 0,
        })
        .default_fonts(RunFonts::new().ascii("Calibri").hi_ansi("Calibri"))
        .default_size(SIZE)
        .add_paragraph(Paragraph::new().add_run(Run::new().add_text(title).bold().size(28)))
        .add_paragraph(Paragraph::new().add_run(Run::new().add_text(intro).size(18)))
        .add_table(table);
    let mut out = Cursor::new(Vec::new());
    docx.build()
        .pack(&mut out)
        .map_err(|e| ExportError::Chronology(e.to_string()))?;
    Ok(out.into_inner())
}
