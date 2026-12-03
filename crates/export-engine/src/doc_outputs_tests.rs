//! Tests for Bates-stamped document copies and the chronology files.

use std::io::{Cursor, Read};

use ingest_docs::testkit as docs_kit;
use lopdf::{Object, Stream, dictionary};
use vault_core::hash::sha256_bytes;
use vault_core::model::{DateSource, Document, DocumentKind, EmailMeta, TextMethod};

use crate::testkit::{
    export_time, fictional_png, loader, sample_extras, sample_input, sample_request,
};
use crate::{
    CopyMethod, DocumentOriginal, ExportRequest, ItemAnnotations, chronology_file_names,
    chronology_rows, document_copies_json, make_document_copies, render_exhibit_pdf,
    write_chronology_docx, write_chronology_xlsx, write_document_copies,
};

fn doc(name: &str, kind: DocumentKind, bytes: &[u8]) -> Document {
    Document {
        id: format!("doc-{name}"),
        sha256: sha256_bytes(bytes),
        size_bytes: bytes.len() as u64,
        original_name: name.to_string(),
        original_path: format!("/Users/example/Case/{name}"),
        kind,
        mime_type: None,
        title: format!("Title of {name}"),
        text: None,
        text_method: TextMethod::Embedded,
        document_date_utc: Some(export_time()),
        date_source: Some(DateSource::FileModified),
        detected_dates: Vec::new(),
        email: None,
        page_count: None,
        local_path: None,
        notes: Vec::new(),
    }
}

/// A 4-page PDF: Letter upright, A4 turned 90°, a small page turned 270°, Legal turned 180°.
/// The media box and rotation of the last two come from the page tree (inherited).
fn rotated_mixed_pdf() -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mid_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
    let mut page = |parent, text: &str, extra: lopdf::Dictionary| {
        let content =
            format!("BT /F1 14 Tf 72 300 Td (ORIGINAL {text}) Tj ET 0.5 g 1 0 0 1 50 50 cm");
        let c = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let mut d = dictionary! { "Type" => "Page", "Parent" => parent, "Contents" => c };
        for (k, v) in extra {
            d.set(k, v);
        }
        doc.add_object(d)
    };
    let p1 = page(
        pages_id,
        "P1",
        dictionary! { "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Resources" => resources },
    );
    let p2 = page(
        pages_id,
        "P2",
        dictionary! { "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()], "Rotate" => 90, "Resources" => resources },
    );
    let p3 = page(
        mid_id,
        "P3",
        dictionary! { "MediaBox" => vec![10.into(), 20.into(), 410.into(), 620.into()] },
    );
    let p4 = page(mid_id, "P4", dictionary! { "Rotate" => 180 });
    doc.objects.insert(
        mid_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Parent" => pages_id, "Kids" => vec![p3.into(), p4.into()], "Count" => 2,
            "Rotate" => 270, "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 1008.into()],
        }),
    );
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![p1.into(), p2.into(), mid_id.into()], "Count" => 4,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("saves");
    out
}

/// The sample text PDF, encrypted with an empty user password (opens without one).
fn encrypted_pdf() -> Vec<u8> {
    let plain = docs_kit::text_pdf("Locked", None, &["Encrypted original"]).expect("pdf");
    let mut doc = lopdf::Document::load_mem(&plain).expect("loads");
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("0123456789abcdef"),
        ],
    );
    let version = lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner-secret",
        user_password: "",
        key_length: 128,
        permissions: lopdf::Permissions::all(),
    };
    let state = lopdf::EncryptionState::try_from(version).expect("state");
    doc.encrypt(&state).expect("encrypts");
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("saves");
    out
}

/// Each page's (CropBox, MediaBox) as numbers.
fn page_boxes(bytes: &[u8]) -> Vec<([f32; 4], [f32; 4])> {
    let doc = lopdf::Document::load_mem(bytes).expect("opens");
    let read = |id, key: &[u8]| -> [f32; 4] {
        let arr = doc
            .get_dictionary(id)
            .expect("page")
            .get(key)
            .expect("box")
            .as_array()
            .expect("array");
        let n: Vec<f32> = arr.iter().map(|o| o.as_float().expect("number")).collect();
        [n[0], n[1], n[2], n[3]]
    };
    doc.get_pages()
        .values()
        .map(|&id| (read(id, b"CropBox"), read(id, b"MediaBox")))
        .collect()
}

/// The sample text PDF with a signature field and `/SigFlags 3`, like a DocuSign file.
fn signed_pdf() -> Vec<u8> {
    let plain = docs_kit::text_pdf("Signed plan", None, &["Signed by both parents"]).expect("pdf");
    let mut doc = lopdf::Document::load_mem(&plain).expect("loads");
    let sig = doc.add_object(dictionary! {
        "Type" => "Sig", "Filter" => "Adobe.PPKLite",
        "ByteRange" => vec![0.into(), 10.into(), 20.into(), 30.into()],
        "Contents" => Object::string_literal("fictional"),
    });
    let field = doc.add_object(
        dictionary! { "FT" => "Sig", "T" => Object::string_literal("Signature1"), "V" => sig },
    );
    let form = doc.add_object(dictionary! { "Fields" => vec![field.into()], "SigFlags" => 3 });
    let root = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .expect("root");
    doc.get_object_mut(root)
        .and_then(Object::as_dict_mut)
        .expect("catalog")
        .set("AcroForm", form);
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("saves");
    out
}

/// Every page's content (all streams joined, decompressed), by page.
fn page_contents(bytes: &[u8]) -> Vec<String> {
    let doc = lopdf::Document::load_mem(bytes).expect("stamped copy opens");
    doc.get_pages()
        .values()
        .map(|&id| String::from_utf8_lossy(&doc.get_page_content(id)).into_owned())
        .collect()
}

fn request() -> ExportRequest {
    sample_request()
}

#[test]
fn pdfs_are_stamped_on_every_page_and_numbering_continues() {
    let req = request();
    let one = docs_kit::text_pdf("Schedule", None, &docs_kit::TEXT_PDF_LINES).expect("pdf");
    let scanned = docs_kit::scanned_pdf(docs_kit::OCR_SAMPLE_PNG).expect("pdf");
    let multi = docs_kit::pdf_with_pages(
        &[
            docs_kit::SamplePage::Text(&["page one"]),
            docs_kit::SamplePage::Text(&["page two"]),
            docs_kit::SamplePage::Picture(docs_kit::OCR_SAMPLE_PNG),
        ],
        "Three pages",
        None,
    )
    .expect("pdf");
    let rotated = rotated_mixed_pdf();
    let docs = [
        doc("schedule.pdf", DocumentKind::Pdf, &one),
        doc("scan.pdf", DocumentKind::Pdf, &scanned),
        doc("three.pdf", DocumentKind::Pdf, &multi),
        doc("rotated.pdf", DocumentKind::Pdf, &rotated),
    ];
    let bytes = [&one, &scanned, &multi, &rotated];
    let originals: Vec<DocumentOriginal> = docs
        .iter()
        .zip(bytes)
        .map(|(d, b)| DocumentOriginal {
            document: d,
            bytes: b,
        })
        .collect();

    let copies = make_document_copies(&originals, &req, 57).expect("copies");
    assert_eq!(copies.folder, "Exhibit A documents");
    let expected_pages = [1u32, 1, 3, 4];
    let mut next = 57u64;
    for (copy, pages) in copies.copies.iter().zip(expected_pages) {
        assert_eq!(copy.method, CopyMethod::StampedPdf, "{copy:?}");
        assert_eq!(copy.page_count, Some(pages));
        assert_eq!(
            copy.bates_first.as_deref(),
            Some(req.bates_label_for(next).as_str())
        );
        let name = copy.file_name.as_deref().expect("name");
        assert!(name.starts_with(&format!("EX-A-{next:04} D-")), "{name}");
        assert!(name.ends_with(".pdf"));
        assert_eq!(copy.sha256.as_ref(), Some(&sha256_bytes(&copy.bytes)));
        assert_ne!(copy.sha256.as_ref(), Some(&copy.original_sha256));

        let contents = page_contents(&copy.bytes);
        assert_eq!(contents.len(), pages as usize);
        for (i, content) in contents.iter().enumerate() {
            let label = req.bates_label_for(next + i as u64);
            assert!(
                content.contains(&format!("({label}) Tj")),
                "page {i}: no {label}"
            );
            assert!(
                content.contains("In re the Marriage of Example"),
                "page {i}: no case"
            );
            assert!(content.contains("Exhibit A"), "page {i}: no exhibit");
        }
        next += u64::from(pages);
    }
    assert_eq!(copies.next_bates, 57 + 9);

    // The rotated file: the original drawing is still there, wrapped, and each rotation
    // got its own matrix so the stamp sits in the new strip below the visible page.
    let rotated_pages = page_contents(&copies.copies[3].bytes);
    assert!(rotated_pages[0].contains("(ORIGINAL P1) Tj"));
    // The visible page grows by 24 pt at its displayed bottom edge (a different side of
    // the user space for each rotation), and the stamp is drawn in that new strip.
    assert!(rotated_pages[0].contains("1 0 0 1 0 -24 cm"));
    assert!(
        rotated_pages[1].contains("0 1 -1 0 619 0 cm"),
        "{}",
        rotated_pages[1]
    );
    assert!(
        rotated_pages[2].contains("0 -1 1 0 -14 620 cm"),
        "{}",
        rotated_pages[2]
    );
    assert!(
        rotated_pages[3].contains("-1 0 0 -1 612 1032 cm"),
        "{}",
        rotated_pages[3]
    );
    // The original drawing is clipped to its old visible area.
    assert!(rotated_pages[0].contains("q\n0 0 612 792 re W n"));
    assert!(rotated_pages[2].contains("q\n10 20 400 600 re W n"));
    for p in &rotated_pages {
        assert!(p.trim_start().starts_with('q'));
    }
    let boxes = page_boxes(&copies.copies[3].bytes);
    assert_eq!(
        boxes,
        vec![
            ([0.0, -24.0, 612.0, 792.0], [0.0, -24.0, 612.0, 792.0]),
            ([0.0, 0.0, 619.0, 842.0], [0.0, 0.0, 619.0, 842.0]),
            ([-14.0, 20.0, 410.0, 620.0], [-14.0, 20.0, 410.0, 620.0]),
            ([0.0, 0.0, 612.0, 1032.0], [0.0, 0.0, 612.0, 1032.0]),
        ]
    );
    // Originals untouched.
    assert_eq!(sha256_bytes(&rotated), docs[3].sha256);
}

#[test]
fn encrypted_openable_pdf_is_stamped_and_said_so() {
    let req = request();
    let locked = encrypted_pdf();
    let d = doc("locked.pdf", DocumentKind::Pdf, &locked);
    let copies = make_document_copies(
        &[DocumentOriginal {
            document: &d,
            bytes: &locked,
        }],
        &req,
        1,
    )
    .expect("copies");
    let c = &copies.copies[0];
    assert_eq!(c.method, CopyMethod::StampedPdf, "{:?}", c.note);
    assert!(c.note.as_deref().unwrap_or_default().contains("encrypted"));
    assert!(page_contents(&c.bytes)[0].contains("(EX-A-0001) Tj"));
}

#[test]
fn pictures_and_text_documents_become_stamped_pages() {
    let req = request();
    let png = fictional_png(400, 300);
    let eml = docs_kit::SAMPLE_EML.as_bytes();
    let csv = docs_kit::SAMPLE_CSV.as_bytes();
    let txt = docs_kit::SAMPLE_TXT.as_bytes();
    let md = docs_kit::SAMPLE_MD.as_bytes();
    let docx = docs_kit::docx("Holiday schedule", &docs_kit::DOCX_PARAGRAPHS).expect("docx");
    let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic not really".to_vec();
    let broken = b"%PDF-1.7\nthis is not a PDF at all".to_vec();

    let mut email = doc("pickup.eml", DocumentKind::Email, eml);
    email.text = Some("Hi Jordan,\n\nI will pick the kids up on Friday.\n\nAlex".into());
    email.date_source = Some(DateSource::EmailHeader);
    email.email = Some(EmailMeta {
        from: Some("Alex Example <alex@example.com>".into()),
        to: vec!["Jordan Sample <jordan@example.com>".into()],
        cc: Vec::new(),
        subject: Some("Pickup on Friday".into()),
        message_id: None,
        attachment_names: vec!["schedule.pdf".into()],
    });
    let mut word = doc("holiday.docx", DocumentKind::Docx, &docx);
    word.text = Some(docs_kit::DOCX_PARAGRAPHS.join("\n\n"));
    let mut wrong = doc("wrong.txt", DocumentKind::Text, txt);
    wrong.sha256 = sha256_bytes(b"something else");

    let docs = [
        doc("whiteboard.png", DocumentKind::Image, &png),
        email,
        doc("expenses.csv", DocumentKind::Csv, csv),
        doc("call-log.txt", DocumentKind::Text, txt),
        doc("journal.md", DocumentKind::Markdown, md),
        word,
        doc("IMG_0001.HEIC", DocumentKind::Image, &heic),
        doc("damaged.pdf", DocumentKind::Pdf, &broken),
        wrong,
    ];
    let bytes: [&[u8]; 9] = [&png, eml, csv, txt, md, &docx, &heic, &broken, txt];
    let originals: Vec<DocumentOriginal> = docs
        .iter()
        .zip(bytes)
        .map(|(d, b)| DocumentOriginal {
            document: d,
            bytes: b,
        })
        .collect();
    let copies = make_document_copies(&originals, &req, 10).expect("copies");
    let methods: Vec<CopyMethod> = copies.copies.iter().map(|c| c.method).collect();
    use CopyMethod::*;
    assert_eq!(
        methods,
        [
            ImagePage,
            TextPages,
            TextPages,
            TextPages,
            TextPages,
            TextPages,
            CopiedUnstamped,
            CopiedUnstamped,
            Skipped
        ]
    );
    // Stamped ones: one page each here, numbered on without gaps.
    let stamped: Vec<_> = copies.copies.iter().filter(|c| c.is_stamped()).collect();
    assert_eq!(stamped.len(), 6);
    for (next, c) in (10u64..).zip(stamped) {
        assert_eq!(c.page_count, Some(1), "{}", c.original_name);
        assert_eq!(c.bates_first, Some(req.bates_label_for(next)));
        let text = crate::tests::pdf_text_for_tests(&c.bytes);
        assert!(
            text.contains(&req.bates_label_for(next)),
            "{}: {text}",
            c.original_name
        );
        assert!(
            text.contains("Original file:"),
            "{}: {text}",
            c.original_name
        );
        let squeezed: String = text.split_whitespace().collect();
        assert!(
            squeezed.contains(&c.original_sha256.0),
            "{}: {text}",
            c.original_name
        );
    }
    let email_text = crate::tests::pdf_text_for_tests(&copies.copies[1].bytes);
    assert!(email_text.contains("Pickup on Friday"));
    assert!(email_text.contains("alex@example.com"));
    assert!(email_text.contains("I will pick the kids up on Friday."));
    // Unstamped copies are exact; the mismatched one has no file.
    let heic_copy = &copies.copies[6];
    assert_eq!(heic_copy.bytes, heic);
    assert_eq!(
        heic_copy.file_name.as_deref(),
        Some("Not stamped - D-7 IMG_0001.HEIC")
    );
    assert!(
        heic_copy
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("HEIC")
    );
    assert_eq!(copies.copies[7].bytes, broken);
    assert!(copies.copies[8].file_name.is_none());

    // Written as new files, never over existing ones.
    let dir = tempfile::tempdir().expect("tempdir");
    let written = write_document_copies(dir.path(), &copies).expect("written");
    assert_eq!(written.len(), 8);
    for path in &written {
        assert!(path.starts_with(dir.path().join("Exhibit A documents")));
    }
    assert!(write_document_copies(dir.path(), &copies).is_err());
}

#[test]
fn copies_can_be_turned_off_and_custody_lists_hashes() {
    let mut req = request();
    let pdf = docs_kit::text_pdf("One", None, &["one"]).expect("pdf");
    let d = doc("one.pdf", DocumentKind::Pdf, &pdf);
    let originals = [DocumentOriginal {
        document: &d,
        bytes: &pdf,
    }];

    let copies = make_document_copies(&originals, &req, 20).expect("copies");
    let json = document_copies_json(&copies, &req);
    let entry = &json["copies"][0];
    assert_eq!(entry["original_sha256"], d.sha256.0);
    assert_eq!(entry["sha256"], sha256_bytes(&copies.copies[0].bytes).0);
    assert_eq!(entry["bates_first"], "EX-A-0020");
    assert_eq!(entry["page_count"], 1);
    assert_eq!(entry["file"], "Exhibit A documents/EX-A-0020 D-1 one.pdf");
    assert_eq!(json["bates_last"], "EX-A-0020");

    req.include_document_copies = false;
    let none = make_document_copies(&originals, &req, 20).expect("copies");
    assert!(none.copies.is_empty());
    assert_eq!(none.next_bates, 20);
}

#[test]
fn same_named_unstampable_photos_get_their_own_files() {
    let req = request();
    let a = b"\0\0\0\x18ftypheic\0\0\0\0mif1first phone".to_vec();
    let b = b"\0\0\0\x18ftypheic\0\0\0\0mif1second phone".to_vec();
    let c = b"\0\0\0\x18ftypheic\0\0\0\0mif1third, other case".to_vec();
    let docs = [
        doc("IMG_0001.HEIC", DocumentKind::Other("heic".into()), &a),
        doc("IMG_0001.HEIC", DocumentKind::Other("heic".into()), &b),
        doc("img_0001.heic", DocumentKind::Other("heic".into()), &c),
    ];
    let originals: Vec<DocumentOriginal> = docs
        .iter()
        .zip([&a, &b, &c])
        .map(|(d, bytes)| DocumentOriginal { document: d, bytes })
        .collect();
    let copies = make_document_copies(&originals, &req, 1).expect("copies");
    let names: Vec<&str> = copies
        .copies
        .iter()
        .map(|c| c.file_name.as_deref().expect("name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "Not stamped - D-1 IMG_0001.HEIC",
            "Not stamped - D-2 IMG_0001.HEIC",
            "Not stamped - D-3 img_0001.heic",
        ]
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let written = write_document_copies(dir.path(), &copies).expect("written");
    assert_eq!(written.len(), 3);
    assert_eq!(std::fs::read(&written[1]).expect("read"), b);
}

#[test]
fn unique_names_ignore_letter_case() {
    let mut taken = std::collections::HashSet::new();
    let n = |s: &str, t: &mut std::collections::HashSet<String>| {
        crate::doc_copies::unique_name(s.to_string(), t)
    };
    assert_eq!(n("a.pdf", &mut taken), "a.pdf");
    assert_eq!(n("A.PDF", &mut taken), "A (2).PDF");
    assert_eq!(n("a.pdf", &mut taken), "a (3).pdf");
    assert_eq!(n("noext", &mut taken), "noext");
    assert_eq!(n("NOEXT", &mut taken), "NOEXT (2)");
}

#[test]
fn signed_pdf_is_stamped_with_a_note_about_the_signature() {
    let req = request();
    let signed = signed_pdf();
    let plain = docs_kit::text_pdf("Plain", None, &["Not signed"]).expect("pdf");
    let d1 = doc("plan.pdf", DocumentKind::Pdf, &signed);
    let d2 = doc("plain.pdf", DocumentKind::Pdf, &plain);
    let copies = make_document_copies(
        &[
            DocumentOriginal {
                document: &d1,
                bytes: &signed,
            },
            DocumentOriginal {
                document: &d2,
                bytes: &plain,
            },
        ],
        &req,
        1,
    )
    .expect("copies");
    let c = &copies.copies[0];
    assert_eq!(c.method, CopyMethod::StampedPdf);
    let note = c.note.as_deref().unwrap_or_default();
    assert!(note.contains("digitally signed"), "{note}");
    assert!(note.contains("documents/"), "{note}");
    assert!(copies.copies[1].note.is_none());
    assert_eq!(sha256_bytes(&signed), d1.sha256);
}

#[test]
fn very_long_message_is_cut_in_the_spreadsheet_only() {
    let req = request();
    let long: String = "Long pasted message. ".repeat(2_000); // 42,000 characters
    let row = crate::ChronologyRow {
        at_utc: None,
        date: None,
        local: None,
        time: "No date".into(),
        from: "Alex Example".into(),
        to: "Sam Example".into(),
        service: "iMessage".into(),
        what: long.clone(),
        tags: String::new(),
        private_note: None,
        bates: "EX-A-0012".into(),
        item_id: "MSG-LONG".into(),
    };
    let xlsx = write_chronology_xlsx(std::slice::from_ref(&row), &req).expect("xlsx");
    let strings = unzip(&xlsx, "xl/sharedStrings.xml");
    assert!(strings.contains("[text continues; see Bates EX-A-0012 in the exhibit PDF]"));
    assert!(!strings.contains(&long));
    let docx = write_chronology_docx(std::slice::from_ref(&row), &req).expect("docx");
    let body = unzip(&docx, "word/document.xml");
    assert_eq!(body.matches("Long pasted message.").count(), 2_000);
}

fn unzip(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip file");
    let mut file = zip.by_name(name).expect(name);
    let mut out = String::new();
    file.read_to_string(&mut out).expect("utf-8");
    out
}

#[test]
fn chronology_lists_selected_messages_and_documents() {
    let req = request();
    let (input, blobs) = sample_input();
    let extras = sample_extras();
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("pdf");
    let mut notes = ItemAnnotations::default();
    notes
        .private_notes
        .insert("MSG-0004".into(), vec!["MY PRIVATE THOUGHT".into()]);
    notes
        .tags
        .insert(extras.documents[0].id.clone(), vec!["School".into()]);

    let rows = chronology_rows(&input, &extras, &req, &pdf, None, &notes).expect("rows");
    let ids: Vec<&str> = rows.iter().map(|r| r.item_id.as_str()).collect();
    for selected in ["MSG-0004", "MSG-0007", "MSG-0010"] {
        assert!(ids.contains(&selected), "{ids:?}");
    }
    for context in ["MSG-0003", "MSG-0005", "MSG-0006", "MSG-0009", "MSG-0011"] {
        assert!(!ids.contains(&context), "context {context} listed");
    }
    assert_eq!(rows.len(), 5);
    assert!(rows.windows(2).all(|w| w[0].at_utc <= w[1].at_utc));
    let m4 = rows.iter().find(|r| r.item_id == "MSG-0004").expect("row");
    assert_eq!(Some(&m4.bates), pdf.message_bates.get("MSG-0004"));
    assert!(m4.bates.starts_with("EX-A-"));
    assert!(m4.private_note.is_none());
    assert!(m4.tags.contains("Custody / Parenting Time"));
    assert!(
        m4.time.ends_with("PST") || m4.time.ends_with("PDT"),
        "{}",
        m4.time
    );
    let d1 = rows
        .iter()
        .find(|r| r.item_id == extras.documents[0].id)
        .expect("doc row");
    assert_eq!(d1.service, "Document");
    assert!(
        d1.what.contains("PDF") && d1.what.contains("metadata"),
        "{}",
        d1.what
    );
    assert_eq!(d1.tags, "School");

    let (docx_name, xlsx_name) = chronology_file_names(&req);
    assert_eq!(docx_name, "Exhibit A chronology.docx");
    assert_eq!(xlsx_name, "Exhibit A chronology.xlsx");

    let xlsx = write_chronology_xlsx(&rows, &req).expect("xlsx");
    let sheet = unzip(&xlsx, "xl/worksheets/sheet1.xml");
    let strings = unzip(&xlsx, "xl/sharedStrings.xml");
    assert!(sheet.contains("<pane ") && sheet.contains("state=\"frozen\""));
    assert!(sheet.contains("<autoFilter"));
    assert!(sheet.contains("<cols>"));
    // Data rows 2..=6; the Date column is a number (an Excel date), not a string.
    assert!(sheet.contains("<row r=\"6\""));
    assert!(!sheet.contains("<row r=\"7\""));
    let a2 = sheet
        .split("<c r=\"A2\"")
        .nth(1)
        .and_then(|rest| rest.split("</c>").next())
        .expect("cell A2");
    assert!(
        !a2.contains("t=\"s\"") && a2.contains("<v>4"),
        "A2 is not a date: {a2}"
    );
    assert!(strings.contains("What it says") && strings.contains("Bates page"));
    assert!(strings.contains(&m4.bates));
    assert!(!strings.contains("Private note"));
    assert!(!strings.contains("MY PRIVATE THOUGHT"));
    assert!(unzip(&xlsx, "xl/styles.xml").contains("yyyy-mm-dd"));

    let docx = write_chronology_docx(&rows, &req).expect("docx");
    let body = unzip(&docx, "word/document.xml");
    assert!(body.contains("w:orient=\"landscape\""), "landscape");
    assert!(body.contains("<w:tbl>"));
    assert!(body.contains("MSG-0004") && body.contains(&m4.bates));
    assert!(!body.contains("MY PRIVATE THOUGHT"));
    assert!(body.contains("Private notes are not included."));

    // Private notes only when asked for.
    let mut with_notes = req.clone();
    with_notes.include_private_notes = true;
    let rows = chronology_rows(&input, &extras, &with_notes, &pdf, None, &notes).expect("rows");
    let xlsx = write_chronology_xlsx(&rows, &with_notes).expect("xlsx");
    let strings = unzip(&xlsx, "xl/sharedStrings.xml");
    assert!(strings.contains("Private note") && strings.contains("MY PRIVATE THOUGHT"));
}

#[test]
fn chronology_takes_document_bates_from_the_stamped_copies() {
    let req = request();
    let (input, blobs) = sample_input();
    let mut extras = sample_extras();
    let pdf_bytes = docs_kit::pdf_with_pages(
        &[
            docs_kit::SamplePage::Text(&["a"]),
            docs_kit::SamplePage::Text(&["b"]),
        ],
        "Calendar",
        None,
    )
    .expect("pdf");
    extras.documents[0].sha256 = sha256_bytes(&pdf_bytes);
    let exhibit = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("pdf");
    let first = req.bates_start + u64::from(exhibit.page_count);
    let copies = make_document_copies(
        &[DocumentOriginal {
            document: &extras.documents[0],
            bytes: &pdf_bytes,
        }],
        &req,
        first,
    )
    .expect("copies");
    let rows = chronology_rows(
        &input,
        &extras,
        &req,
        &exhibit,
        Some(&copies),
        &ItemAnnotations::default(),
    )
    .expect("rows");
    let row = rows
        .iter()
        .find(|r| r.item_id == extras.documents[0].id)
        .expect("row");
    assert_eq!(
        row.bates,
        format!(
            "{} to {}",
            req.bates_label_for(first),
            req.bates_label_for(first + 1)
        )
    );
}
