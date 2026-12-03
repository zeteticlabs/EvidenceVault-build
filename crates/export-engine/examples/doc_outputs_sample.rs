//! Writes the fictional sample exhibit with its document outputs into a folder: the exhibit
//! PDF, Bates-stamped copies of five fictional documents (a two-page PDF, a PDF with a page
//! turned 90°, a picture, an email and a CSV), the chronology (.docx and .xlsx) and the
//! chain-of-custody JSON with the copies listed.
//!
//! `cargo run -p export-engine --features testkit --example doc_outputs_sample -- <dir>`

use std::path::PathBuf;

use export_engine::testkit::{
    export_time, fictional_png, loader, sample_extras, sample_input, sample_request,
};
use export_engine::{
    DocumentOriginal, ItemAnnotations, chronology_file_names, chronology_rows,
    document_copies_json, exhibit_custody_json, make_document_copies, render_exhibit_pdf,
    write_chronology_docx, write_chronology_xlsx, write_document_copies,
};
use ingest_docs::testkit as kit;
use lopdf::{Object, Stream, dictionary};
use vault_core::hash::sha256_bytes;
use vault_core::model::{DateSource, Document, DocumentKind, EmailMeta, TextMethod};

/// One Letter page upright and one A4 page with `/Rotate 90`.
fn rotated_pdf() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut doc = lopdf::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for (text, rotate, w, h) in [
        ("Upright Letter page (fictional)", 0, 612, 792),
        ("A4 page shown turned 90 degrees (fictional)", 90, 595, 842),
    ] {
        let content = format!(
            "BT /F1 18 Tf 72 {} Td ({text}) Tj ET 0 0 1 RG 4 w 36 36 {} {} re S",
            h - 100,
            w - 72,
            h - 72
        );
        let c = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => c, "Rotate" => rotate,
            "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(out)
}

fn document(name: &str, kind: DocumentKind, bytes: &[u8], title: &str) -> Document {
    Document {
        id: format!("sample-{name}"),
        sha256: sha256_bytes(bytes),
        size_bytes: bytes.len() as u64,
        original_name: name.into(),
        original_path: format!("/Users/example/Case/{name}"),
        kind,
        mime_type: None,
        title: title.into(),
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: doc_outputs_sample <dir>")?;
    std::fs::create_dir_all(&dir)?;

    let two_pages = kit::pdf_with_pages(
        &[
            kit::SamplePage::Text(&kit::TEXT_PDF_LINES),
            kit::SamplePage::Picture(kit::OCR_SAMPLE_PNG),
        ],
        "Parenting Time Schedule",
        None,
    )?;
    let rotated = rotated_pdf()?;
    let photo = fictional_png(640, 480);
    let eml = kit::SAMPLE_EML.as_bytes().to_vec();
    let csv = kit::SAMPLE_CSV.as_bytes().to_vec();

    let mut email = document("pickup.eml", DocumentKind::Email, &eml, "Pickup on Friday");
    email.text = Some(
        "Hi Jordan,\n\nI will pick the kids up on Friday, March 7, 2025 at 5 pm.\nThe schedule \
         is attached.\n\nAlex"
            .into(),
    );
    email.date_source = Some(DateSource::EmailHeader);
    email.email = Some(EmailMeta {
        from: Some("Alex Example <alex@example.com>".into()),
        to: vec!["Jordan Sample <jordan@example.com>".into()],
        cc: vec!["Casey Placeholder <casey@example.com>".into()],
        subject: Some("Pickup on Friday".into()),
        message_id: Some("<pickup-0001@example.com>".into()),
        attachment_names: vec!["schedule.pdf".into()],
    });
    let docs = vec![
        document(
            "parenting-schedule.pdf",
            DocumentKind::Pdf,
            &two_pages,
            "Parenting Time Schedule",
        ),
        document(
            "turned-page.pdf",
            DocumentKind::Pdf,
            &rotated,
            "Turned page",
        ),
        document("garden.png", DocumentKind::Image, &photo, "Garden photo"),
        email,
        document("expenses.csv", DocumentKind::Csv, &csv, "Expenses"),
    ];
    let bytes = [&two_pages, &rotated, &photo, &eml, &csv];

    let (input, blobs) = sample_input();
    let mut extras = sample_extras();
    extras.documents = docs.clone();
    let req = sample_request();
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs))?;
    std::fs::write(dir.join("Exhibit A.pdf"), &pdf.bytes)?;

    let originals: Vec<DocumentOriginal> = docs
        .iter()
        .zip(bytes)
        .map(|(d, b)| DocumentOriginal {
            document: d,
            bytes: b,
        })
        .collect();
    let copies = make_document_copies(
        &originals,
        &req,
        req.bates_start + u64::from(pdf.page_count),
    )?;
    let written = write_document_copies(&dir, &copies)?;

    let rows = chronology_rows(
        &input,
        &extras,
        &req,
        &pdf,
        Some(&copies),
        &ItemAnnotations::default(),
    )?;
    let (docx_name, xlsx_name) = chronology_file_names(&req);
    std::fs::write(dir.join(docx_name), write_chronology_docx(&rows, &req)?)?;
    std::fs::write(dir.join(xlsx_name), write_chronology_xlsx(&rows, &req)?)?;

    let mut custody = exhibit_custody_json(&input, &extras, &req, &pdf)?;
    if let serde_json::Value::Object(map) = &mut custody {
        map.insert(
            "document_copies".into(),
            document_copies_json(&copies, &req),
        );
    }
    std::fs::write(
        dir.join("chain-of-custody.json"),
        serde_json::to_vec_pretty(&custody)?,
    )?;
    eprintln!(
        "exhibit {} to {}; {} copies written; {} chronology rows",
        pdf.bates_first,
        pdf.bates_last,
        written.len(),
        rows.len()
    );
    Ok(())
}
