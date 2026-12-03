//! Tests for the export engine. All data is fictional (see `testkit`).

use std::process::Command;
use std::time::Instant;

use chrono::{Duration, TimeZone, Utc};
use typst::layout::{Frame, FrameItem};
use typst::text::TextItem;
use typst_layout::PagedDocument;
use vault_core::hash::sha256_bytes;
use vault_core::model::{Attachment, DateSource, Handle, Service, Sha256Hex};

use crate::testkit::{
    ALEX, BlobMap, fictional_png, large_input, loader, rendition_of, sample_documents,
    sample_extras, sample_input, sample_request,
};
use crate::view::{document_date_line, fmt_local};
use crate::{
    CSV_HEADER, CUSTODY_FORMAT_VERSION, EMOJI_FONT_TTF, EXHIBIT_CSV_HEADER, ExhibitExtras,
    ExportError, ExportRequest, PacketMessage, PacketRole, RenderedPdf, TaggedPacket,
    TranscriptInput, chain_of_custody_json, exhibit_custody_json, owner_number, render_exhibit_pdf,
    render_transcript_pdf, write_csv, write_exhibit_csv,
};

/// [`pdf_text`] for the other test modules.
pub(crate) fn pdf_text_for_tests(bytes: &[u8]) -> String {
    pdf_text(bytes)
}

/// Text of a PDF, from `pdftotext` when it is installed, otherwise from `lopdf`.
/// Whitespace runs are collapsed to one space so line breaks do not matter.
fn pdf_text(bytes: &[u8]) -> String {
    // Set EXPORT_ENGINE_TEST_LOPDF=1 to check the pure-Rust path on a machine with pdftotext.
    let raw = if std::env::var_os("EXPORT_ENGINE_TEST_LOPDF").is_some() {
        lopdf_text(bytes)
    } else {
        pdftotext(bytes).unwrap_or_else(|| lopdf_text(bytes))
    };
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn pdftotext(bytes: &[u8]) -> Option<String> {
    let dir = tempfile::tempdir().ok()?;
    let path = dir.path().join("in.pdf");
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftotext")
        .arg("-enc")
        .arg("UTF-8")
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn lopdf_text(bytes: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(bytes).expect("lopdf parses the PDF");
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    doc.extract_text(&pages).expect("lopdf extracts text")
}

fn lopdf_page_count(bytes: &[u8]) -> usize {
    lopdf::Document::load_mem(bytes)
        .expect("lopdf parses the PDF")
        .get_pages()
        .len()
}

fn render(input: &TranscriptInput, req: &ExportRequest, blobs: &BlobMap) -> RenderedPdf {
    render_transcript_pdf(input, req, &loader(blobs)).expect("renders")
}

#[test]
fn sample_renders_with_cover_bates_and_messages() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);

    assert!(pdf.page_count >= 2, "cover plus transcript");
    assert_eq!(lopdf_page_count(&pdf.bytes), pdf.page_count as usize);
    assert_eq!(pdf.bates_first, "EX-A-0001");
    assert_eq!(pdf.bates_last, format!("EX-A-{:04}", pdf.page_count));
    assert_eq!(pdf.sha256, sha256_bytes(&pdf.bytes));

    let text = pdf_text(&pdf.bytes);
    for needle in [
        "Chain-of-Custody & SHA-256 Verification Certificate",
        "In re the Marriage of Example (fictional sample)",
        "Exhibit A",
        "Can you confirm pickup Friday at 5:30 at the school?",
        "Alex Example +15550101",
        "Device owner",
        "Mon Mar 3, 2025 2:14:00 PM PST",
        "2025-03-03 22:14:00 UTC",
        "Mon Mar 10, 2025 9:40:00 AM PDT",
        "Edited Thu Mar 6, 2025 5:34:00 PM PST",
        "I said 6:00.",
        "Unsent by the sender at Thu Mar 6, 2025 5:33:00 PM PST (2025-03-07 01:33:00 UTC).",
        "Deleted by the device owner on Mon Mar 10, 2025 10:30:00 AM PDT (2025-03-10 17:30:00 UTC); recovered from Recently Deleted.",
        "Ok 👍",
        "bundled monochrome Noto Emoji font",
        "Liked by Alex Example (+15550101)",
        "(reaction removed)",
        "In reply to Alex Example",
        "File not in source",
        "Image shown",
        "chain-of-custody.json",
        "Appendix A",
        "Appendix B",
        "iPhone16,2",
        "Page 1 of",
    ] {
        assert!(text.contains(needle), "PDF text lacks {needle:?}");
    }
    let range = format!("EX-A-0001 to {} ({} pages)", pdf.bates_last, pdf.page_count);
    assert!(text.contains(&range), "missing {range:?}");
    for page in 1..=pdf.page_count {
        let bates = format!("EX-A-{page:04}");
        let of = format!("Page {page} of {}", pdf.page_count);
        assert!(text.contains(&bates), "missing {bates}");
        assert!(text.contains(&of), "missing {of}");
    }

    // Every message has a Bates page, never on the cover, in transcript order.
    assert_eq!(pdf.message_bates.len(), input.messages.len());
    let pages: Vec<&String> = input
        .messages
        .iter()
        .map(|m| &pdf.message_bates[&m.guid])
        .collect();
    assert!(pages.iter().all(|b| b.as_str() != "EX-A-0001"));
    assert!(pages.windows(2).all(|w| w[0] <= w[1]));

    // Attachment outcomes.
    assert_eq!(pdf.attachments.len(), 3);
    assert!(pdf.attachments[0].image_shown);
    assert_eq!(pdf.attachments[1].status, "File not in source");
}

#[test]
fn hostile_text_is_laid_out_literally() {
    let hostile = [
        "#panic()",
        "#{ panic(\"boom\") }",
        "]",
        "\\",
        "$x^2$",
        "<evmsg>",
        "@evmsg",
        "// not a comment",
        "/* not a block comment */",
        "`raw`",
        "```rust fn main() {}```",
        "*not bold* _not emph_",
        "= Not a heading",
        "#set page(width: 1pt)",
        "#import \"/data.json\"",
        "#image(\"/main.typ\")",
        "#read(\"/data.json\")",
        "\"quoted\" & 'single' ~ nbsp",
        "#let x = 1; #x",
    ];
    let (mut input, blobs) = sample_input();
    let base = input.messages[0].clone();
    input.messages = hostile
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut m = base.clone();
            m.guid = format!("HOSTILE-{i}");
            m.source_rowid = 5000 + i as i64;
            m.sent_utc = base.sent_utc + Duration::minutes(i as i64);
            m.text = Some((*text).to_string());
            m.subject = (i == 0).then(|| "#panic(\"subject\")".to_string());
            m
        })
        .collect();
    input.attachments.clear();
    input.handles = vec![Handle {
        key: ALEX.into(),
        raw: ALEX.into(),
        display_name: Some("Alex #strong[Example] $pi$".into()),
        service: Some(Service::IMessage),
    }];
    let mut req = sample_request();
    req.case_name = "Case ] #panic() <x> @y".into();
    req.title = Some("Title `raw` \\ $".into());

    let pdf = render(&input, &req, &blobs);
    assert_eq!(pdf.message_bates.len(), hostile.len());

    let text = pdf_text(&pdf.bytes);
    for needle in hostile {
        let needle = needle.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(&needle),
            "hostile text {needle:?} not shown literally"
        );
    }
    for needle in [
        "#panic(\"subject\")",
        "Alex #strong[Example] $pi$",
        "Case ] #panic() <x> @y",
        "Title `raw` \\ $",
    ] {
        assert!(text.contains(needle), "{needle:?} not shown literally");
    }
}

#[test]
fn same_input_and_export_time_give_identical_bytes() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let a = render(&input, &req, &blobs);
    let b = render(&input, &req, &blobs);
    assert_eq!(a.bytes, b.bytes);
    assert_eq!(a.sha256, b.sha256);

    let mut later = sample_request();
    later.exported_at_utc += Duration::hours(1);
    let c = render(&input, &later, &blobs);
    assert_ne!(a.sha256, c.sha256, "the export time is printed and stamped");
}

#[test]
fn two_thousand_messages_render_in_reasonable_time() {
    let input = large_input(2_000);
    let req = sample_request();
    let started = Instant::now();
    let pdf = render(&input, &req, &BlobMap::new());
    let secs = started.elapsed().as_secs_f64();
    eprintln!(
        "2,000 messages: {} pages in {secs:.2} s ({} bytes)",
        pdf.page_count,
        pdf.bytes.len()
    );
    assert!(pdf.page_count > 50);
    assert_eq!(pdf.message_bates.len(), 2_000);
    assert_eq!(pdf.bates_last, format!("EX-A-{:04}", pdf.page_count));
    assert!(secs < 180.0, "took {secs:.1} s");
}

#[test]
fn custom_bates_numbers_are_padded_and_consecutive() {
    let (input, blobs) = sample_input();
    let mut req = sample_request();
    req.bates_prefix = "SMITH".into();
    req.bates_start = 120;
    req.bates_digits = 6;
    let pdf = render(&input, &req, &blobs);
    assert_eq!(pdf.bates_first, "SMITH000120");
    assert_eq!(
        pdf.bates_last,
        format!("SMITH{:06}", 120 + pdf.page_count - 1)
    );
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("SMITH000120"));
    assert!(text.contains(&pdf.bates_last));
}

#[test]
fn invalid_requests_are_refused() {
    let (input, blobs) = sample_input();
    let mut req = sample_request();
    req.bates_digits = 0;
    assert!(matches!(
        render_transcript_pdf(&input, &req, &loader(&blobs)),
        Err(ExportError::InvalidRequest(_))
    ));
    let mut req = sample_request();
    req.case_name = "  ".into();
    assert!(matches!(
        render_transcript_pdf(&input, &req, &loader(&blobs)),
        Err(ExportError::InvalidRequest(_))
    ));
}

#[test]
fn empty_transcript_still_renders_a_certificate() {
    let (mut input, blobs) = sample_input();
    input.messages.clear();
    input.attachments.clear();
    let pdf = render(&input, &sample_request(), &blobs);
    assert!(pdf.page_count >= 2);
    assert!(pdf_text(&pdf.bytes).contains("No messages match the selection."));
}

fn image_attachment(guid: &str, message_guid: &str, bytes: &[u8]) -> Attachment {
    Attachment {
        guid: guid.into(),
        message_guid: message_guid.into(),
        device_path: None,
        transfer_name: Some(format!("{guid}.PNG")),
        mime_type: Some("image/png".into()),
        uti: None,
        size_bytes: Some(bytes.len() as u64),
        sha256: Some(sha256_bytes(bytes)),
        local_path: None,
        rendition: None,
        missing: false,
    }
}

#[test]
fn images_are_checked_against_their_hash_and_bad_images_never_break_layout() {
    let (mut input, mut blobs) = sample_input();
    let good = fictional_png(40, 30);
    let tampered_original = fictional_png(41, 30);
    let corrupt = b"\x89PNG\r\n\x1a\nnot really a png".to_vec();
    let heic_bytes = b"fictional heic bytes".to_vec();
    let rendition_png = fictional_png(30, 40);

    let tampered = image_attachment("ATT-T", "MSG-0001", &tampered_original);
    let broken = image_attachment("ATT-C", "MSG-0001", &corrupt);
    let mut heic = image_attachment("ATT-H", "MSG-0001", &heic_bytes);
    heic.mime_type = Some("image/heic".into());
    heic.rendition = Some(rendition_of(&rendition_png));
    let mut heic_no_copy = image_attachment("ATT-N", "MSG-0001", &heic_bytes);
    heic_no_copy.mime_type = Some("image/heic".into());
    let plain = image_attachment("ATT-G", "MSG-0001", &good);

    // The tampered blob is stored under the hash of different bytes.
    blobs.insert(sha256_bytes(&tampered_original), good.clone());
    blobs.insert(sha256_bytes(&corrupt), corrupt.clone());
    blobs.insert(sha256_bytes(&heic_bytes), heic_bytes.clone());
    blobs.insert(sha256_bytes(&rendition_png), rendition_png.clone());
    blobs.insert(sha256_bytes(&good), good.clone());

    input.messages[0].attachment_guids = vec![
        "ATT-T".into(),
        "ATT-C".into(),
        "ATT-H".into(),
        "ATT-N".into(),
        "ATT-G".into(),
    ];
    input
        .attachments
        .extend([tampered, broken, heic, heic_no_copy, plain]);

    let pdf = render(&input, &sample_request(), &blobs);
    let outcome = |guid: &str| {
        pdf.attachments
            .iter()
            .find(|o| o.guid == guid)
            .expect("outcome")
    };
    assert!(!outcome("ATT-T").image_shown);
    assert!(outcome("ATT-T").status.contains("do not match"));
    assert!(!outcome("ATT-C").image_shown);
    assert!(outcome("ATT-H").image_shown);
    assert_eq!(
        outcome("ATT-H").shown_sha256,
        Some(sha256_bytes(&rendition_png))
    );
    assert!(!outcome("ATT-N").image_shown);
    assert!(outcome("ATT-N").status.contains("no JPEG/PNG copy"));
    assert!(outcome("ATT-G").image_shown);
    // First references go to the first message's attachments.
    assert_eq!(outcome("ATT-T").reference, "A-1");
}

#[test]
fn csv_has_one_quoted_row_per_message_with_bates_pages() {
    let (mut input, blobs) = sample_input();
    input.messages[0].text = Some("Comma, \"quote\"\nand a new line".into());
    input.messages[2].text = Some("=HYPERLINK(\"http://example.com\")".into());
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);

    let mut out = Vec::new();
    write_csv(&input, &req, Some(&pdf), &mut out).expect("csv");
    let mut reader = csv::Reader::from_reader(out.as_slice());
    let headers = reader.headers().expect("header").clone();
    assert_eq!(headers.get(0), Some("bates_page"));
    assert_eq!(headers.get(7), Some("text"));
    let rows: Vec<csv::StringRecord> = reader.records().map(|r| r.expect("row")).collect();
    assert_eq!(rows.len(), input.messages.len());

    assert_eq!(&rows[0][7], "Comma, \"quote\"\nand a new line");
    assert_eq!(&rows[0][0], pdf.message_bates["MSG-0001"].as_str());
    assert_eq!(&rows[0][1], "Mon Mar 3, 2025 2:14:00 PM PST");
    assert_eq!(&rows[0][2], "2025-03-03 22:14:00 UTC");
    assert_eq!(&rows[0][3], "Alex Example");
    assert_eq!(&rows[0][4], "'+15550101");
    assert_eq!(&rows[0][5], "received");
    assert_eq!(&rows[1][3], "Device owner");
    assert_eq!(&rows[1][5], "sent");
    assert_eq!(&rows[2][7], "'=HYPERLINK(\"http://example.com\")");
    assert!(rows[4][10].contains("A-1 IMG_0001.PNG [sha256 "));
    assert!(rows[4][10].contains("A-2 IMG_0002.HEIC [file not in source]"));
    assert!(rows[5][8].contains("2 earlier version(s)"));
    assert_eq!(&rows[6][9], "yes (2025-03-07 01:33:00 UTC)");
    // The Phase 1 layout is unchanged.
    assert!(rows.iter().all(|r| r.len() == CSV_HEADER.len()));

    // The exhibit CSV adds the Recently Deleted column (and empty packet columns).
    let mut out = Vec::new();
    write_exhibit_csv(
        &input,
        &ExhibitExtras::default(),
        &req,
        Some(&pdf),
        &mut out,
    )
    .expect("csv");
    let mut reader = csv::Reader::from_reader(out.as_slice());
    let header: Vec<String> = reader
        .headers()
        .expect("header")
        .iter()
        .map(str::to_string)
        .collect();
    assert_eq!(header, EXHIBIT_CSV_HEADER);
    let rows: Vec<csv::StringRecord> = reader.records().collect::<Result<_, _>>().expect("rows");
    let deleted_row = rows
        .iter()
        .find(|r| &r[13] == "MSG-0010")
        .expect("deleted message row");
    assert_eq!(
        &deleted_row[15],
        "recently deleted (2025-03-10 17:30:00 UTC)"
    );
    assert_eq!(&rows[0][15], "");
    // Not a packet: no role or tags.
    assert!(rows.iter().all(|r| r[16].is_empty() && r[17].is_empty()));

    // Without a PDF the Bates column is blank.
    let mut out = Vec::new();
    write_csv(&input, &req, None, &mut out).expect("csv");
    let mut reader = csv::Reader::from_reader(out.as_slice());
    assert!(reader.records().all(|r| r.expect("row").get(0) == Some("")));
}

#[test]
fn chain_of_custody_carries_pdf_hash_and_every_attachment_hash() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let json = chain_of_custody_json(&input, &req, &pdf);

    assert_eq!(json["format"], crate::custody::CUSTODY_FORMAT);
    assert_eq!(json["pdf"]["sha256"], pdf.sha256.0);
    assert_eq!(json["pdf"]["page_count"], pdf.page_count);
    assert_eq!(json["pdf"]["bates_first"], "EX-A-0001");
    assert_eq!(json["pdf"]["bates_last"], pdf.bates_last);
    assert_eq!(json["export"]["timezone"], "America/Los_Angeles");
    assert_eq!(json["export"]["exported_at_utc"], "2026-11-30T18:00:00Z");
    assert_eq!(
        json["extraction_records"][0]["source_files"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    let atts = json["attachments"].as_array().expect("attachments");
    assert_eq!(atts.len(), input.attachments.len());
    assert_eq!(atts[0]["reference"], "A-1");
    assert_eq!(
        atts[0]["sha256"],
        input.attachments[0]
            .sha256
            .as_ref()
            .map(|h| h.0.clone())
            .unwrap_or_default()
    );
    assert_eq!(atts[0]["image_shown_in_pdf"], true);
    assert_eq!(atts[1]["missing_from_source"], true);
    let msgs = json["messages"].as_array().expect("messages");
    assert_eq!(msgs.len(), input.messages.len());
    assert_eq!(msgs[0]["bates"], pdf.message_bates["MSG-0001"]);
    assert_eq!(json["counts"]["images_shown"], 1);
}

#[test]
fn local_times_carry_the_zone_abbreviation() {
    let winter = Utc
        .with_ymd_and_hms(2025, 1, 15, 20, 0, 0)
        .single()
        .expect("time");
    let summer = Utc
        .with_ymd_and_hms(2025, 7, 15, 20, 0, 0)
        .single()
        .expect("time");
    assert_eq!(
        fmt_local(winter, chrono_tz::America::New_York),
        "Wed Jan 15, 2025 3:00:00 PM EST"
    );
    assert_eq!(
        fmt_local(summer, chrono_tz::America::New_York),
        "Tue Jul 15, 2025 4:00:00 PM EDT"
    );
}

#[test]
fn unknown_handles_and_missing_records_are_shown_plainly() {
    let (mut input, blobs) = sample_input();
    input.messages[0].sender = Some("+15550177".into());
    input.messages[1].attachment_guids = vec!["ATT-UNKNOWN".into()];
    input.messages[2].reply_to_guid = Some("NOT-IN-EXPORT".into());
    let pdf = render(&input, &sample_request(), &blobs);
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("No contact name +15550177"));
    assert!(text.contains("Attachment record not in this export"));
    assert!(text.contains("In reply to a message not included in this export"));
}

#[test]
fn blob_loader_is_asked_once_per_hash() {
    use std::cell::Cell;
    let (mut input, blobs) = sample_input();
    // Two attachments with the same bytes.
    let mut twin = input.attachments[0].clone();
    twin.guid = "ATT-TWIN".into();
    input.messages[0].attachment_guids = vec!["ATT-TWIN".into()];
    input.attachments.push(twin);
    let calls = Cell::new(0);
    let counting = |hash: &Sha256Hex| {
        calls.set(calls.get() + 1);
        blobs.get(hash).cloned()
    };
    let pdf = render_transcript_pdf(&input, &sample_request(), &counting).expect("renders");
    assert_eq!(calls.get(), 1);
    assert_eq!(pdf.attachments.iter().filter(|o| o.image_shown).count(), 2);
}

#[test]
fn control_and_layout_characters_do_not_break_rendering() {
    let (mut input, blobs) = sample_input();
    let odd = [
        "nul \u{0} inside",
        "object \u{FFFC} replacement",
        "carriage\rreturn",
        "right-to-left \u{202E}override\u{202C} end",
        "zero\u{200B}width",
        "tab\tstop",
        "",
        "   ",
    ];
    for (m, text) in input.messages.iter_mut().zip(odd) {
        m.text = Some(text.to_string());
    }
    let pdf = render(&input, &sample_request(), &blobs);
    assert_eq!(pdf.message_bates.len(), input.messages.len());
    assert!(pdf_text(&pdf.bytes).contains("object"));
}

fn csv_rows(input: &TranscriptInput, req: &ExportRequest, pdf: &RenderedPdf) -> Vec<Vec<String>> {
    let mut bytes = Vec::new();
    write_csv(input, req, Some(pdf), &mut bytes).expect("csv");
    csv::Reader::from_reader(bytes.as_slice())
        .records()
        .map(|r| r.expect("row").iter().map(str::to_string).collect())
        .collect()
}

#[test]
fn exported_selection_is_on_the_cover_and_in_custody() {
    let (input, blobs) = sample_input();
    let mut req = sample_request();
    req.export_selection =
        Some("Alex Example (+15550101); sent at or after Mon Mar 3, 2025".into());
    let pdf = render(&input, &req, &blobs);
    // Cover rows are a two-column grid, so the text layer lists labels and values apart.
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("Exported selection"));
    assert!(text.contains("Alex Example (+15550101); sent at or after Mon Mar 3, 2025"));
    // The record's own selection is labelled as the import's, not the exhibit's.
    assert!(text.contains("Import selection"));
    assert!(!text.contains(" Selection "));
    let json = chain_of_custody_json(&input, &req, &pdf);
    assert_eq!(
        json["export"]["selection"],
        "Alex Example (+15550101); sent at or after Mon Mar 3, 2025"
    );
}

#[test]
fn device_owner_is_shown_with_the_owner_number() {
    let (input, blobs) = sample_input();
    assert_eq!(input.owner_handle.as_deref(), Some("+1 555 0100"));
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("Device owner +1 555 0100 Sent"), "{text}");
    let rows = csv_rows(&input, &req, &pdf);
    let sent = rows.iter().find(|r| r[5] == "sent").expect("a sent row");
    // The CSV marks cells starting with '+' as text, as it does for every phone number.
    assert_eq!(
        (sent[3].as_str(), sent[4].as_str()),
        ("Device owner", "'+1 555 0100")
    );
    let json = chain_of_custody_json(&input, &req, &pdf);
    let owner_msg = json["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find(|m| {
            m["sender"]
                .as_str()
                .is_some_and(|s| s.starts_with("Device owner"))
        })
        .expect("an owner message");
    assert_eq!(owner_msg["sender"], "Device owner (+1 555 0100)");

    // Without a number (a Mac chat.db), the PDF says it is not recorded.
    let mut no_number = input.clone();
    no_number.owner_handle = None;
    let text = pdf_text(&render(&no_number, &req, &blobs).bytes);
    assert!(text.contains("Device owner number not recorded"));
    assert!(text.contains("does not record the owner's phone number or Apple ID"));

    // The number is used only when every record agrees on it.
    let mut records = input.records.clone();
    assert_eq!(owner_number(&records).as_deref(), Some("+1 555 0100"));
    let mut other = records[0].clone();
    if let Some(d) = other.device.as_mut() {
        d.phone_number = Some("+1 555 0199".into());
    }
    records.push(other.clone());
    assert_eq!(owner_number(&records), None);
    other.device = None;
    assert_eq!(owner_number(&[input.records[0].clone(), other]), None);
}

#[test]
fn characters_no_font_can_draw_are_listed_under_the_message() {
    let (mut input, blobs) = sample_input();
    // Egyptian hieroglyphs: in none of the bundled fonts (emoji are, since Noto Emoji).
    input.messages[0].text = Some("\u{13000}\u{13000}\u{13000} \u{1F621}".into());
    input.messages[1].text = Some("Plain text, caf\u{e9}.".into());
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    assert_eq!(pdf.messages_with_unshown_characters, 1);
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("Characters not shown"), "{text}");
    assert!(text.contains("U+13000 ×3"));
    assert!(!text.contains("U+1F621"), "the emoji font draws U+1F621");
    let json = chain_of_custody_json(&input, &req, &pdf);
    assert_eq!(json["counts"]["messages_with_unshown_characters"], 1);
}

#[test]
fn unrecorded_sender_has_no_made_up_handle() {
    let (mut input, blobs) = sample_input();
    input.handles.push(Handle {
        key: "unknown-handle-0".into(),
        raw: String::new(),
        display_name: None,
        service: None,
    });
    let idx = input
        .messages
        .iter()
        .position(|m| !m.is_from_me)
        .expect("a received message");
    input.messages[idx].sender = Some("unknown-handle-0".into());
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("Sender not recorded in the source (handle_id 0) Received"));
    assert!(!text.contains("unknown-handle-0"));
    let rows = csv_rows(&input, &req, &pdf);
    let row = rows
        .iter()
        .find(|r| r[3].starts_with("Sender not recorded"))
        .expect("row");
    assert_eq!(row[4], "");
}

#[test]
fn delivered_and_read_say_whose_action_they_record() {
    let (mut input, blobs) = sample_input();
    let sent = input
        .messages
        .iter()
        .position(|m| m.is_from_me)
        .expect("sent");
    let received = input
        .messages
        .iter()
        .position(|m| !m.is_from_me)
        .expect("received");
    let t = input.messages[sent].sent_utc + Duration::minutes(1);
    input.messages[sent].read_utc = Some(t);
    input.messages[received].read_utc = Some(t);
    let text = pdf_text(&render(&input, &sample_request(), &blobs).bytes);
    assert!(text.contains("Delivered to recipient"));
    assert!(text.contains("Read by recipient"));
    assert!(text.contains("Read by device owner"));
    for day in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
        assert!(
            !text.contains(&format!("· Read {day}")),
            "an unattributed read time"
        );
    }

    // In a group chat a read time on a sent message cannot name the reader.
    input.chats[0].is_group = true;
    let text = pdf_text(&render(&input, &sample_request(), &blobs).bytes);
    assert!(text.contains("Read receipt"));
    assert!(text.contains("does not record which participant"));
}

#[test]
fn missing_contact_names_are_described_neutrally() {
    let (mut input, blobs) = sample_input();
    for h in &mut input.handles {
        h.display_name = None;
    }
    let text = pdf_text(&render(&input, &sample_request(), &blobs).bytes);
    assert!(!text.contains("Not in contacts"));
    assert!(text.contains("Conversation with +15550101"));
    assert!(text.contains("No contact name +15550101"));
    // The sample record lists no contacts database, and the cover says so.
    assert!(text.contains("Contacts database"));
    assert!(text.contains("None read in this extraction"));

    input.records[0]
        .source_files
        .push(vault_core::model::HashedFile {
            logical_path: "HomeDomain/Library/AddressBook/AddressBook.sqlitedb".into(),
            sha256: sha256_bytes(b"fictional address book"),
            size_bytes: 4096,
        });
    let text = pdf_text(&render(&input, &sample_request(), &blobs).bytes);
    assert!(text.contains("Read: HomeDomain/Library/AddressBook/"));
    assert!(!text.contains("None read in this extraction"));
}

#[test]
fn refused_attachment_shows_the_vault_reason() {
    let (mut input, blobs) = sample_input();
    let att = input
        .attachments
        .iter_mut()
        .find(|a| a.mime_type.as_deref() == Some("application/pdf"))
        .expect("the non-image attachment");
    att.sha256 = None;
    let guid = att.guid.clone();
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let outcome = pdf
        .attachments
        .iter()
        .find(|o| o.guid == guid)
        .expect("outcome");
    assert_eq!(
        outcome.status,
        "Listed without a SHA-256: its bytes were not extracted"
    );

    let reason = "File did not match its recorded SHA-256 when imported; not stored in the vault";
    input
        .attachment_problems
        .insert(guid.clone(), reason.into());
    let pdf = render(&input, &req, &blobs);
    assert!(pdf_text(&pdf.bytes).contains("did not match its recorded SHA-256 when imported"));
    let json = chain_of_custody_json(&input, &req, &pdf);
    let entry = json["attachments"]
        .as_array()
        .expect("attachments")
        .iter()
        .find(|a| a["guid"] == guid.as_str())
        .expect("entry");
    assert_eq!(entry["vault_problem"], reason);
    assert_eq!(entry["status_in_pdf"], reason);
    assert_eq!(entry["sha256"], serde_json::Value::Null);
}

// ------------------------------------------------------------------ Phase 2: fidelity

/// Every run of shaped text in a laid-out document, in page order.
fn text_items(doc: &PagedDocument) -> Vec<TextItem> {
    fn walk(frame: &Frame, out: &mut Vec<TextItem>) {
        for (_, item) in frame.items() {
            match item {
                FrameItem::Group(group) => walk(&group.frame, out),
                FrameItem::Text(text) => out.push(text.clone()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for page in doc.pages() {
        walk(&page.frame, &mut out);
    }
    out
}

fn laid_out_items(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    blobs: &BlobMap,
) -> Vec<TextItem> {
    let laid_out = crate::pdf::lay_out(input, extras, req, &loader(blobs)).expect("lays out");
    text_items(&laid_out.document)
}

#[test]
fn thumbs_up_emoji_is_drawn_with_a_real_glyph_from_noto_emoji() {
    let (mut input, blobs) = sample_input();
    input.messages[1].text = Some("Sounds good \u{1F44D}".into());
    input.messages[2].text = Some(
        "\u{1F44D}\u{1F3FD} \u{2764}\u{FE0F} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}".into(),
    );
    let req = sample_request();
    let items = laid_out_items(&input, &ExhibitExtras::default(), &req, &blobs);

    let thumbs: Vec<&TextItem> = items
        .iter()
        .filter(|t| t.text.contains('\u{1F44D}'))
        .collect();
    assert!(!thumbs.is_empty(), "a text run holds the thumbs-up");
    for run in &thumbs {
        assert_eq!(run.font.font().info().family, "Noto Emoji");
        assert!(!run.glyphs.is_empty());
        // Glyph 0 is .notdef: an empty box.
        assert!(run.glyphs.iter().all(|g| g.id != 0), "{:?}", run.glyphs);
    }
    // Skin tone, heart with VS16 and a ZWJ family come out as glyphs too.
    for needle in ['\u{1F3FD}', '\u{2764}', '\u{1F467}'] {
        let run = items
            .iter()
            .find(|t| t.text.contains(needle))
            .unwrap_or_else(|| panic!("no run with U+{:04X}", needle as u32));
        assert!(
            run.glyphs.iter().all(|g| g.id != 0),
            "U+{:04X}",
            needle as u32
        );
    }
    // Ordinary text keeps the serif.
    let plain = items
        .iter()
        .find(|t| t.text.contains("Sounds"))
        .expect("plain run");
    assert_eq!(plain.font.font().info().family, "Libertinus Serif");

    let pdf = render(&input, &req, &blobs);
    assert_eq!(pdf.messages_with_unshown_characters, 0);
    assert!(
        pdf.bytes.windows(9).any(|w| w == b"NotoEmoji"),
        "the PDF embeds the emoji font"
    );
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("Sounds good \u{1F44D}"), "{text}");
    assert!(!text.contains("Characters not shown"));
}

#[test]
fn bundled_emoji_font_is_the_licensed_noto_emoji() {
    assert_eq!(
        sha256_bytes(EMOJI_FONT_TTF).0,
        "de6c18832938afc99caf132b39d6a30a19bac7f2e812e28db2535b4608d27551"
    );
    let ofl = include_str!("../fonts/OFL.txt");
    assert!(ofl.contains("SIL OPEN FONT LICENSE Version 1.1"));
    let (input, blobs) = sample_input();
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let json = chain_of_custody_json(&input, &req, &pdf);
    assert_eq!(json["format_version"], CUSTODY_FORMAT_VERSION);
    let font = &json["export"]["bundled_fonts"][0];
    assert_eq!(font["family"], "Noto Emoji");
    assert_eq!(font["license"], "SIL Open Font License 1.1");
    assert_eq!(font["sha256"], sha256_bytes(EMOJI_FONT_TTF).0);
}

#[test]
fn unsent_and_recently_deleted_are_stated_with_their_times() {
    let (mut input, blobs) = sample_input();
    // Without recorded times the PDF says so instead of inventing one.
    input.messages[6].unsent_utc = None;
    input.messages[9].deleted_utc = None;
    // A partly unsent message.
    input.messages[1].unsent_parts = 2;
    input.messages[1].unsent_utc = Some(
        Utc.with_ymd_and_hms(2025, 3, 3, 22, 30, 0)
            .single()
            .expect("time"),
    );
    let req = sample_request();
    let pdf = render(&input, &req, &blobs);
    let text = pdf_text(&pdf.bytes);
    for needle in [
        "Unsent by the sender (the source does not record when).",
        "Deleted by the device owner (the source does not record when); recovered from Recently Deleted.",
        "2 part(s) of this message were unsent by the sender at Mon Mar 3, 2025 2:30:00 PM PST",
        "1 message(s) deleted by the device owner and recovered from Recently Deleted",
        "2 message(s) unsent, wholly or in part, by their sender",
    ] {
        assert!(text.contains(needle), "PDF text lacks {needle:?}");
    }
    // Being deleted or unsent never shows as an edit.
    assert!(!text.contains("Edited Mon Mar 10"));

    let json = chain_of_custody_json(&input, &req, &pdf);
    let msgs = json["messages"].as_array().expect("messages");
    let deleted = msgs
        .iter()
        .find(|m| m["guid"] == "MSG-0010")
        .expect("deleted message");
    assert_eq!(deleted["recently_deleted"], true);
    assert_eq!(deleted["deleted_utc"], serde_json::Value::Null);
    assert_eq!(deleted["edited_utc"], serde_json::Value::Null);
    assert_eq!(json["counts"]["messages_recently_deleted"], 1);
    assert_eq!(json["counts"]["messages_unsent"], 2);
}

#[test]
fn tagged_packet_marks_selected_lightens_context_and_counts_gaps() {
    let (input, blobs) = sample_input();
    let extras = sample_extras();
    let req = sample_request();
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let text = pdf_text(&pdf.bytes);

    for needle in [
        "Exhibit packet",
        "Tagged exhibit packet",
        "Messages tagged Custody / Parenting Time, Contradiction are marked “Selected”",
        "Each is shown with the 1 message before it and the 1 message after it",
        "±1 message",
        "3 selected · 5 context · 5 left out between or around them",
        "SELECTED",
        "Context",
        "… 2 messages not included …",
        "… 3 messages not included …",
        "Tags: Contradiction · Custody / Parenting Time",
        "In reply to a message left out of this packet",
    ] {
        assert!(text.contains(needle), "PDF text lacks {needle:?}\n{text}");
    }
    // Messages outside the packet are not reproduced; the gap row stands in for them.
    assert!(!text.contains("Can you confirm pickup Friday"));
    assert!(!text.contains("Sending the school calendar"));
    // Context messages show no tags (MSG-0003 has one).
    assert!(!text.contains("Tags: Agreement / Promise"));
    // The leading gap sits above its day header.
    let gap = text.find("… 2 messages not included …").expect("gap");
    let day = text.find("Monday, March 3, 2025").expect("day");
    assert!(gap < day);

    // Only packet messages get Bates pages; only their attachments get references.
    let packet_guids: Vec<&str> = extras
        .packet
        .as_ref()
        .map(|p| p.messages.iter().map(|m| m.guid.as_str()).collect())
        .unwrap_or_default();
    assert_eq!(pdf.message_bates.len(), packet_guids.len());
    assert!(
        packet_guids
            .iter()
            .all(|g| pdf.message_bates.contains_key(*g))
    );
    let refs: Vec<&str> = pdf.attachments.iter().map(|a| a.guid.as_str()).collect();
    assert_eq!(refs, ["ATT-0001", "ATT-0002"]);

    // Context is lighter than selected text.
    let items = laid_out_items(&input, &extras, &req, &blobs);
    let fill_of = |needle: &str| {
        let run = items
            .iter()
            .find(|t| t.text.contains(needle))
            .unwrap_or_else(|| panic!("no run with {needle:?}"));
        format!("{:?}", run.fill)
    };
    let selected = fill_of("Forget the weekend plan");
    let context = fill_of("Practice moved to 4");
    assert_ne!(selected, context);
    assert_eq!(context, fill_of("I will check the dates tonight."));
}

#[test]
fn packet_custody_json_and_csv_carry_roles_tags_and_gaps() {
    let (input, blobs) = sample_input();
    let extras = sample_extras();
    let req = sample_request();
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let json = exhibit_custody_json(&input, &extras, &req, &pdf).expect("custody");

    assert_eq!(json["packet"]["context_messages"], 1);
    assert_eq!(json["packet"]["selected"], 3);
    assert_eq!(json["packet"]["context"], 5);
    assert_eq!(json["packet"]["omitted_total"], 5);
    assert_eq!(
        json["packet"]["selected_by_tags"],
        serde_json::json!(["Custody / Parenting Time", "Contradiction"])
    );
    assert_eq!(json["counts"]["messages"], 8);
    let msgs = json["messages"].as_array().expect("messages");
    assert_eq!(msgs.len(), 8);
    assert_eq!(msgs[0]["guid"], "MSG-0003");
    assert_eq!(msgs[0]["packet_role"], "context");
    assert_eq!(msgs[0]["omitted_before"], 2);
    assert_eq!(msgs[0]["tags"], serde_json::json!(["Agreement / Promise"]));
    let unsent = msgs
        .iter()
        .find(|m| m["guid"] == "MSG-0007")
        .expect("unsent");
    assert_eq!(unsent["packet_role"], "selected");
    assert_eq!(unsent["unsent"], true);
    assert_eq!(unsent["unsent_utc"], "2025-03-07T01:33:00Z");
    assert_eq!(unsent["bates"], pdf.message_bates["MSG-0007"]);
    assert_eq!(
        json["attachments"].as_array().map(Vec::len),
        Some(2),
        "only the packet's attachments"
    );

    let mut out = Vec::new();
    write_exhibit_csv(&input, &extras, &req, Some(&pdf), &mut out).expect("csv");
    let mut reader = csv::Reader::from_reader(out.as_slice());
    let rows: Vec<csv::StringRecord> = reader.records().collect::<Result<_, _>>().expect("rows");
    assert_eq!(rows.len(), 8);
    let unsent_row = rows.iter().find(|r| &r[13] == "MSG-0007").expect("row");
    assert_eq!(&unsent_row[16], "selected");
    assert_eq!(&unsent_row[17], "Contradiction; Custody / Parenting Time");
    let context_row = rows.iter().find(|r| &r[13] == "MSG-0005").expect("row");
    assert_eq!(&context_row[16], "context");
}

#[test]
fn packet_must_name_known_messages_once() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let pm = |guid: &str| PacketMessage {
        guid: guid.into(),
        role: PacketRole::Selected,
        tags: Vec::new(),
        omitted_before: 0,
        omitted_after: 0,
    };
    for messages in [
        vec![pm("NOT-A-MESSAGE")],
        vec![pm("MSG-0001"), pm("MSG-0001")],
    ] {
        let extras = ExhibitExtras {
            packet: Some(TaggedPacket {
                context_messages: 0,
                selected_by_tags: Vec::new(),
                messages,
            }),
            documents: Vec::new(),
            recordings: Vec::new(),
        };
        let err = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect_err("refused");
        assert!(matches!(err, ExportError::InvalidRequest(_)), "{err}");
    }

    // An empty packet still gives a certificate, and a trailing gap is shown.
    let mut last = pm("MSG-0001");
    last.omitted_after = 12;
    let extras = ExhibitExtras {
        packet: Some(TaggedPacket {
            context_messages: 0,
            selected_by_tags: Vec::new(),
            messages: vec![last],
        }),
        documents: Vec::new(),
        recordings: Vec::new(),
    };
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("… 12 messages not included …"));
    assert!(text.contains("Messages chosen one by one"));
    assert!(text.contains("No context messages were added around them."));
}

#[test]
fn documents_are_listed_on_the_cover_and_in_custody() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let extras = ExhibitExtras {
        packet: None,
        documents: sample_documents(),
        recordings: Vec::new(),
    };
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let text = pdf_text(&pdf.bytes);
    let docs = sample_documents();
    for needle in [
        "Documents included",
        "D-1 Example School District, Spring 2025 calendar",
        "Spring calendar 2025.pdf · PDF · 2 pages · 48.2 KB (48,213 bytes)",
        "Date: Sat Mar 1, 2025 9:00:00 AM PST (2025-03-01 17:00:00 UTC), from the PDF's own metadata",
        "D-2 Re: Spring break schedule",
        "from the email's Date header",
        "From Alex Example <alex.example@example.com>; to owner@example.com",
        docs[0].sha256.0.as_str(),
        docs[1].sha256.0.as_str(),
    ] {
        assert!(text.contains(needle), "PDF text lacks {needle:?}\n{text}");
    }
    // Every message is still there: documents do not cut the transcript.
    assert_eq!(pdf.message_bates.len(), input.messages.len());

    let json = exhibit_custody_json(&input, &extras, &req, &pdf).expect("custody");
    let listed = json["documents"].as_array().expect("documents");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["reference"], "D-1");
    assert_eq!(listed[0]["original_name"], "Spring calendar 2025.pdf");
    assert_eq!(listed[0]["kind"], "PDF");
    assert_eq!(listed[0]["sha256"], docs[0].sha256.0);
    assert_eq!(listed[0]["size_bytes"], 48_213);
    assert_eq!(listed[0]["document_date_utc"], "2025-03-01T17:00:00Z");
    assert_eq!(listed[0]["date_source"], "PdfMetadata");
    assert_eq!(listed[1]["date_source"], "EmailHeader");
    assert_eq!(json["counts"]["documents"], 2);
    assert_eq!(json["packet"], serde_json::Value::Null);
}

#[test]
fn document_dates_say_where_they_came_from() {
    let mut doc = sample_documents().remove(0);
    let tz = chrono_tz::America::Los_Angeles;
    doc.date_source = Some(DateSource::DetectedInText);
    doc.document_date_utc = Some(
        Utc.with_ymd_and_hms(2025, 3, 17, 12, 0, 0)
            .single()
            .expect("time"),
    );
    assert_eq!(
        document_date_line(&doc, tz),
        "March 17, 2025, found written in the document's text (a calendar date, no time of day)"
    );
    doc.date_source = Some(DateSource::UserSet);
    assert!(document_date_line(&doc, tz).ends_with("set by hand in iOS Evidence Vault"));
    doc.date_source = Some(DateSource::FileModified);
    assert!(document_date_line(&doc, tz).contains("last-modified time"));
    doc.document_date_utc = None;
    assert_eq!(
        document_date_line(&doc, tz),
        "No date found in the document"
    );
}

#[test]
fn found_in_text_dates_keep_their_day_east_of_utc_plus_12() {
    // ingest-docs stores "January 15, 2025" found in a text as noon in the import's zone;
    // noon in Auckland (UTC+13 in January) is 23:00 UTC the day before.
    let mut doc = sample_documents().remove(0);
    let tz = chrono_tz::Pacific::Auckland;
    doc.date_source = Some(DateSource::DetectedInText);
    doc.document_date_utc = Some(
        Utc.with_ymd_and_hms(2025, 1, 14, 23, 0, 0)
            .single()
            .expect("time"),
    );
    assert_eq!(
        document_date_line(&doc, tz),
        "January 15, 2025, found written in the document's text (a calendar date, no time of day)"
    );
    let tonga = chrono_tz::Pacific::Tongatapu;
    doc.document_date_utc = Some(
        Utc.with_ymd_and_hms(2025, 1, 14, 23, 0, 0)
            .single()
            .expect("time"),
    );
    // Noon in Tonga (UTC+13) on January 15 is the same instant.
    assert!(document_date_line(&doc, tonga).starts_with("January 15, 2025,"));
}

#[test]
fn hostile_tags_and_document_names_are_laid_out_literally() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let mut docs = sample_documents();
    docs[0].title = "#set page(fill: red) $x$ <evmsg> @ref".into();
    docs[0].original_name = "]; #panic(\"x\") [.pdf".into();
    let extras = ExhibitExtras {
        packet: Some(TaggedPacket {
            context_messages: 0,
            selected_by_tags: vec!["#strong[tag]".into()],
            messages: vec![PacketMessage {
                guid: "MSG-0002".into(),
                role: PacketRole::Selected,
                tags: vec!["=cmd|' /C calc'!A0".into(), "  ".into(), "*bold*".into()],
                omitted_before: 1,
                omitted_after: 0,
            }],
        }),
        documents: docs,
        recordings: Vec::new(),
    };
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let text = pdf_text(&pdf.bytes);
    assert!(text.contains("#set page(fill: red) $x$ <evmsg> @ref"));
    assert!(text.contains("]; #panic(\"x\") [.pdf"));
    assert!(text.contains("Tags: =cmd|' /C calc'!A0 · *bold*"));
    assert!(text.contains("Messages tagged #strong[tag]"));
    // The hostile title did not add a message label: Bates covers the one message.
    assert_eq!(pdf.message_bates.len(), 1);

    let mut out = Vec::new();
    write_exhibit_csv(&input, &extras, &req, Some(&pdf), &mut out).expect("csv");
    let mut reader = csv::Reader::from_reader(out.as_slice());
    let row = reader.records().next().expect("row").expect("row");
    assert_eq!(&row[17], "'=cmd|' /C calc'!A0; *bold*");
}

#[test]
fn exhibit_with_no_extras_is_the_plain_transcript() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let plain = render(&input, &req, &blobs);
    let same = render_exhibit_pdf(&input, &ExhibitExtras::default(), &req, &loader(&blobs))
        .expect("renders");
    assert_eq!(plain.bytes, same.bytes);
    let mut a = Vec::new();
    let mut b = Vec::new();
    write_csv(&input, &req, Some(&plain), &mut a).expect("csv");
    write_exhibit_csv(
        &input,
        &ExhibitExtras::default(),
        &req,
        Some(&plain),
        &mut b,
    )
    .expect("csv");
    // Same rows; the exhibit CSV only adds columns at the end.
    let rows = |bytes: &[u8]| -> Vec<Vec<String>> {
        csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(bytes)
            .records()
            .map(|r| {
                r.expect("row")
                    .iter()
                    .take(CSV_HEADER.len())
                    .map(str::to_string)
                    .collect()
            })
            .collect()
    };
    assert_eq!(rows(&a), rows(&b));
    assert_eq!(
        chain_of_custody_json(&input, &req, &plain),
        exhibit_custody_json(&input, &ExhibitExtras::default(), &req, &plain).expect("custody")
    );
}

#[test]
fn chat_export_messages_are_called_lines_of_a_weaker_file() {
    let (mut input, blobs) = sample_input();
    let req = sample_request();
    let text = pdf_text(&render(&input, &req, &blobs).bytes);
    assert!(!text.contains("Weaker source"));
    assert!(!text.contains("of the chat export"));

    input.messages[0].guid = "whatsapp:export:0123abcd:4567".into();
    input.messages[0].source_rowid = 12;
    let text = pdf_text(&render(&input, &req, &blobs).bytes);
    for needle in [
        "Weaker source",
        "line 12 of the chat export",
        "Some messages come from a WhatsApp chat export file",
    ] {
        assert!(text.contains(needle), "PDF text lacks {needle:?}");
    }
}
