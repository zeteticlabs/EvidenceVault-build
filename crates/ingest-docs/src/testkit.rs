//! Fictional sample files for tests and UI demos (feature `testkit`). Every name, address and
//! number is made up (`Alex Example`, `example.com`, `+1 555 01xx`).
//!
//! [`write_samples`] writes one of each kind into a folder: a PDF with a text layer, a scanned
//! PDF (picture only), a PNG with known words and an EXIF date, an `.eml`, a 3-message `.mbox`,
//! a `.docx`, a `.csv`, a `.txt` and a `.md`.

use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

use lopdf::content::{Content, Operation};
use lopdf::{Object, Stream, dictionary};

/// A greyscale PNG with three lines of real rendered text ([`OCR_SAMPLE_LINES`]), made by
/// `testdata/make_ocr_sample.py`.
pub const OCR_SAMPLE_PNG: &[u8] = include_bytes!("../testdata/ocr-sample.png");

/// The words drawn in [`OCR_SAMPLE_PNG`], top to bottom.
pub const OCR_SAMPLE_LINES: [&str; 3] =
    ["Pickup moved to Saturday", "Alex Example", "March 3, 2025"];

/// EXIF `DateTimeOriginal` written into the sample photo, and its offset.
pub const SAMPLE_PHOTO_TAKEN: (&str, &str) = ("2025:03:03 09:15:00", "-05:00");

/// Lines of the sample text PDF.
pub const TEXT_PDF_LINES: [&str; 4] = [
    "Parenting Time Schedule",
    "Exchanges happen at Example Elementary School.",
    "Next exchange: 03/14/2025 at 5 pm.",
    "Contact: Alex Example, +1 555 0100",
];

/// A single email with a text body and one attachment.
pub const SAMPLE_EML: &str = "From: Alex Example <alex@example.com>\r\n\
To: Jordan Sample <jordan@example.com>\r\n\
Cc: Casey Placeholder <casey@example.com>\r\n\
Subject: Pickup on Friday\r\n\
Date: Mon, 03 Mar 2025 09:15:00 -0500\r\n\
Message-ID: <pickup-0001@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"sep\"\r\n\
\r\n\
--sep\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Hi Jordan,\r\n\
\r\n\
I will pick the kids up on Friday, March 7, 2025 at 5 pm.\r\n\
The schedule is attached.\r\n\
\r\n\
Alex\r\n\
--sep\r\n\
Content-Type: application/pdf; name=\"schedule.pdf\"\r\n\
Content-Disposition: attachment; filename=\"schedule.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQKJSVFT0YK\r\n\
--sep--\r\n";

/// A mailbox with three messages: plain text, HTML only, and one with a quoted `>From ` line
/// and no subject.
pub const SAMPLE_MBOX: &str = "From alex@example.com Mon Mar  3 09:15:00 2025\n\
From: Alex Example <alex@example.com>\n\
To: Jordan Sample <jordan@example.com>\n\
Subject: Weekend plans\n\
Date: Mon, 03 Mar 2025 09:15:00 -0500\n\
Message-ID: <mbox-1@example.com>\n\
\n\
Can we swap weekends? I can do March 15, 2025 instead.\n\
\n\
From jordan@example.com Tue Mar  4 18:30:00 2025\n\
From: Jordan Sample <jordan@example.com>\n\
To: Alex Example <alex@example.com>\n\
Subject: Re: Weekend plans\n\
Date: Tue, 04 Mar 2025 18:30:00 -0500\n\
Message-ID: <mbox-2@example.com>\n\
Content-Type: text/html; charset=utf-8\n\
\n\
<html><body><p>That works. <b>Pickup at noon</b> on the 15th.</p></body></html>\n\
\n\
From school@example.com Wed Mar  5 08:00:00 2025\n\
From: Example Elementary <office@example.com>\n\
To: Alex Example <alex@example.com>\n\
Date: Wed, 05 Mar 2025 08:00:00 -0500\n\
Message-ID: <mbox-3@example.com>\n\
\n\
Reminder: early dismissal on 3/12/25.\n\
>From the school office, with thanks.\n";

/// A small expenses table.
pub const SAMPLE_CSV: &str = "date,amount,description\n\
2025-03-01,45.00,School lunch account\n\
2025-03-08,120.00,Soccer registration\n";

/// A plain-text note.
pub const SAMPLE_TXT: &str =
    "Called Alex Example on 3/5/25 about the pickup time.\nNo answer; left a message.\n";

/// A Markdown journal entry.
pub const SAMPLE_MD: &str = "# Journal\n\nMarch 10, 2025: exchange went fine, kids were on time.\n";

/// Paragraphs of the sample Word file.
pub const DOCX_PARAGRAPHS: [&str; 3] = [
    "Proposed holiday schedule",
    "Spring break: April 14, 2025 to April 18, 2025 with Alex Example.",
    "Contact +1 555 0101 for changes.",
];

/// Paths of the files [`write_samples`] wrote.
#[derive(Clone, Debug)]
pub struct Samples {
    /// The folder they were written to.
    pub dir: PathBuf,
    /// `parenting-schedule.pdf`: one page with a text layer, title and creation date.
    pub text_pdf: PathBuf,
    /// `scanned-note.pdf`: one picture-only page with [`OCR_SAMPLE_LINES`].
    pub scanned_pdf: PathBuf,
    /// `whiteboard.png`: [`OCR_SAMPLE_PNG`] with an EXIF date ([`SAMPLE_PHOTO_TAKEN`]).
    pub image: PathBuf,
    /// `pickup.eml`: [`SAMPLE_EML`].
    pub eml: PathBuf,
    /// `inbox.mbox`: [`SAMPLE_MBOX`], three messages.
    pub mbox: PathBuf,
    /// `holiday-schedule.docx`: [`DOCX_PARAGRAPHS`].
    pub docx: PathBuf,
    /// `expenses.csv`: [`SAMPLE_CSV`].
    pub csv: PathBuf,
    /// `call-log.txt`: [`SAMPLE_TXT`].
    pub txt: PathBuf,
    /// `journal.md`: [`SAMPLE_MD`].
    pub md: PathBuf,
}

impl Samples {
    /// Every sample file.
    pub fn all(&self) -> Vec<PathBuf> {
        vec![
            self.text_pdf.clone(),
            self.scanned_pdf.clone(),
            self.image.clone(),
            self.eml.clone(),
            self.mbox.clone(),
            self.docx.clone(),
            self.csv.clone(),
            self.txt.clone(),
            self.md.clone(),
        ]
    }
}

/// Writes one sample file of every kind into `dir` (created if needed).
pub fn write_samples(dir: &Path) -> io::Result<Samples> {
    std::fs::create_dir_all(dir)?;
    let put = |name: &str, bytes: &[u8]| -> io::Result<PathBuf> {
        let path = dir.join(name);
        std::fs::write(&path, bytes)?;
        Ok(path)
    };
    Ok(Samples {
        dir: dir.to_path_buf(),
        text_pdf: put(
            "parenting-schedule.pdf",
            &text_pdf(
                "Parenting Time Schedule",
                Some("D:20250301100000-05'00'"),
                &TEXT_PDF_LINES,
            )?,
        )?,
        scanned_pdf: put("scanned-note.pdf", &scanned_pdf(OCR_SAMPLE_PNG)?)?,
        image: put(
            "whiteboard.png",
            &png_with_exif_date(
                OCR_SAMPLE_PNG,
                SAMPLE_PHOTO_TAKEN.0,
                Some(SAMPLE_PHOTO_TAKEN.1),
            )?,
        )?,
        eml: put("pickup.eml", SAMPLE_EML.as_bytes())?,
        mbox: put("inbox.mbox", SAMPLE_MBOX.as_bytes())?,
        docx: put(
            "holiday-schedule.docx",
            &docx("Holiday schedule", &DOCX_PARAGRAPHS)?,
        )?,
        csv: put("expenses.csv", SAMPLE_CSV.as_bytes())?,
        txt: put("call-log.txt", SAMPLE_TXT.as_bytes())?,
        md: put("journal.md", SAMPLE_MD.as_bytes())?,
    })
}

fn pdf_err(e: lopdf::Error) -> io::Error {
    io::Error::other(e.to_string())
}

/// One page of a PDF made by [`pdf_with_pages`].
#[derive(Clone, Copy, Debug)]
pub enum SamplePage<'a> {
    /// Lines of Helvetica text (a real text layer).
    Text(&'a [&'a str]),
    /// A picture only, no text layer: an 8-bit greyscale, non-interlaced PNG.
    Picture(&'a [u8]),
}

/// A one-page PDF with a Helvetica text layer, an `/Info` title and optional `CreationDate`
/// (`D:YYYYMMDDHHmmSS±HH'mm'`).
pub fn text_pdf(title: &str, creation_date: Option<&str>, lines: &[&str]) -> io::Result<Vec<u8>> {
    pdf_with_pages(&[SamplePage::Text(lines)], title, creation_date)
}

/// A one-page "scanned" PDF: only a picture, no text layer. `png` must be 8-bit greyscale and
/// not interlaced (its compressed rows are embedded as they are, with the PNG predictor).
pub fn scanned_pdf(png: &[u8]) -> io::Result<Vec<u8>> {
    pdf_with_pages(&[SamplePage::Picture(png)], "", None)
}

/// A Letter-size PDF with the given pages; an empty `title` and `None` date leave them out.
pub fn pdf_with_pages(
    pages: &[SamplePage<'_>],
    title: &str,
    creation_date: Option<&str>,
) -> io::Result<Vec<u8>> {
    let mut doc = lopdf::Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut kids = Vec::with_capacity(pages.len());
    for page in pages {
        let (resources, operations) = match page {
            SamplePage::Text(lines) => {
                let mut operations = vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 14.into()]),
                    Operation::new("TL", vec![22.into()]),
                    Operation::new("Td", vec![72.into(), 720.into()]),
                ];
                for line in *lines {
                    operations.push(Operation::new("Tj", vec![Object::string_literal(*line)]));
                    operations.push(Operation::new("T*", vec![]));
                }
                operations.push(Operation::new("ET", vec![]));
                (
                    dictionary! { "Font" => dictionary! { "F1" => font_id } },
                    operations,
                )
            }
            SamplePage::Picture(png) => {
                let info = png_info(png)?;
                if info.bit_depth != 8 || info.color_type != 0 || info.interlaced {
                    return Err(io::Error::other(
                        "picture pages need an 8-bit greyscale, non-interlaced PNG",
                    ));
                }
                let (width, height) = (info.width, info.height);
                let mut image = Stream::new(
                    dictionary! {
                        "Type" => "XObject",
                        "Subtype" => "Image",
                        "Width" => i64::from(width),
                        "Height" => i64::from(height),
                        "ColorSpace" => "DeviceGray",
                        "BitsPerComponent" => 8,
                        "Filter" => "FlateDecode",
                        "DecodeParms" => dictionary! {
                            "Predictor" => 15,
                            "Colors" => 1,
                            "BitsPerComponent" => 8,
                            "Columns" => i64::from(width),
                        },
                    },
                    info.idat,
                );
                image.allows_compression = false;
                let image_id = doc.add_object(image);
                // 500 pt wide, placed near the top of the page.
                let w = 500.0f32;
                let h = w * height as f32 / width as f32;
                let operations = vec![
                    Operation::new("q", vec![]),
                    Operation::new(
                        "cm",
                        vec![
                            w.into(),
                            0.into(),
                            0.into(),
                            h.into(),
                            56.into(),
                            (740.0 - h).into(),
                        ],
                    ),
                    Operation::new("Do", vec!["Im1".into()]),
                    Operation::new("Q", vec![]),
                ];
                (
                    dictionary! { "XObject" => dictionary! { "Im1" => image_id } },
                    operations,
                )
            }
        };
        let content = Content { operations }.encode().map_err(pdf_err)?;
        let content_id = doc.add_object(Stream::new(dictionary! {}, content));
        let resources_id = doc.add_object(resources);
        kids.push(Object::from(doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        })));
    }
    let count = i64::try_from(kids.len()).map_err(io::Error::other)?;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut info = lopdf::Dictionary::new();
    if !title.is_empty() {
        info.set("Title", Object::string_literal(title));
    }
    if let Some(date) = creation_date {
        info.set("CreationDate", Object::string_literal(date));
    }
    if !info.is_empty() {
        let info_id = doc.add_object(info);
        doc.trailer.set("Info", info_id);
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(out)
}

struct PngInfo {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    interlaced: bool,
    idat: Vec<u8>,
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// One PNG chunk: its type, its data, and the whole chunk (length, type, data, CRC).
type PngChunk<'a> = ([u8; 4], &'a [u8], &'a [u8]);

/// Chunks of a PNG in order.
fn png_chunks(png: &[u8]) -> io::Result<Vec<PngChunk<'_>>> {
    let bad = || io::Error::other("not a valid PNG");
    let mut rest = png.strip_prefix(PNG_SIGNATURE).ok_or_else(bad)?;
    let mut chunks = Vec::new();
    while !rest.is_empty() {
        let len = u32::from_be_bytes(
            rest.get(0..4)
                .ok_or_else(bad)?
                .try_into()
                .map_err(|_| bad())?,
        ) as usize;
        let whole = rest.get(..len + 12).ok_or_else(bad)?;
        let kind: [u8; 4] = whole[4..8].try_into().map_err(|_| bad())?;
        chunks.push((kind, &whole[8..8 + len], whole));
        rest = &rest[len + 12..];
    }
    Ok(chunks)
}

fn png_info(png: &[u8]) -> io::Result<PngInfo> {
    let chunks = png_chunks(png)?;
    let ihdr = chunks
        .iter()
        .find(|(kind, _, _)| kind == b"IHDR")
        .map(|(_, data, _)| *data)
        .filter(|d| d.len() == 13)
        .ok_or_else(|| io::Error::other("PNG has no header"))?;
    let idat = chunks
        .iter()
        .filter(|(kind, _, _)| kind == b"IDAT")
        .flat_map(|(_, data, _)| data.iter().copied())
        .collect();
    Ok(PngInfo {
        width: u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]),
        height: u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]),
        bit_depth: ihdr[8],
        color_type: ihdr[9],
        interlaced: ihdr[12] != 0,
        idat,
    })
}

/// Adds an `eXIf` chunk with `DateTimeOriginal` (`YYYY:MM:DD HH:MM:SS`) and, when given,
/// `OffsetTimeOriginal` (`±HH:MM`) right after the PNG header.
pub fn png_with_exif_date(png: &[u8], taken: &str, offset: Option<&str>) -> io::Result<Vec<u8>> {
    let ascii = |s: &str| exif::Value::Ascii(vec![s.as_bytes().to_vec()]);
    let date_field = exif::Field {
        tag: exif::Tag::DateTimeOriginal,
        ifd_num: exif::In::PRIMARY,
        value: ascii(taken),
    };
    let offset_field = offset.map(|o| exif::Field {
        tag: exif::Tag::OffsetTimeOriginal,
        ifd_num: exif::In::PRIMARY,
        value: ascii(o),
    });
    let mut writer = exif::experimental::Writer::new();
    writer.push_field(&date_field);
    if let Some(field) = &offset_field {
        writer.push_field(field);
    }
    let mut tiff = Cursor::new(Vec::new());
    writer
        .write(&mut tiff, false)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let tiff = tiff.into_inner();

    let mut chunk = Vec::with_capacity(tiff.len() + 12);
    chunk.extend_from_slice(
        &u32::try_from(tiff.len())
            .map_err(io::Error::other)?
            .to_be_bytes(),
    );
    chunk.extend_from_slice(b"eXIf");
    chunk.extend_from_slice(&tiff);
    chunk.extend_from_slice(&crc32(&chunk[4..]).to_be_bytes());

    let mut out = PNG_SIGNATURE.to_vec();
    for (kind, _, whole) in png_chunks(png)? {
        if &kind == b"eXIf" {
            continue;
        }
        out.extend_from_slice(whole);
        if &kind == b"IHDR" {
            out.extend_from_slice(&chunk);
        }
    }
    Ok(out)
}

/// CRC-32 (IEEE), as PNG chunks use.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A minimal `.docx` with the given paragraphs and a `dc:title`.
pub fn docx(title: &str, paragraphs: &[&str]) -> io::Result<Vec<u8>> {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    let body: String = paragraphs
        .iter()
        .map(|p| {
            format!(
                "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                esc(p)
            )
        })
        .collect();
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
    );
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>{}</dc:title>\
<dcterms:created xsi:type=\"dcterms:W3CDTF\">2025-03-02T10:00:00Z</dcterms:created></cp:coreProperties>",
        esc(title)
    );
    let content_types = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
</Types>";
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
</Relationships>";

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in [
        ("[Content_Types].xml", content_types.to_string()),
        ("_rels/.rels", rels.to_string()),
        ("word/document.xml", document),
        ("docProps/core.xml", core),
    ] {
        zip.start_file(name, options).map_err(io::Error::other)?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(zip.finish().map_err(io::Error::other)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_known_value() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn sample_png_is_greyscale_and_reusable_for_pdf() {
        let info = png_info(OCR_SAMPLE_PNG).unwrap();
        assert_eq!(
            (info.bit_depth, info.color_type, info.interlaced),
            (8, 0, false)
        );
        assert!(
            scanned_pdf(OCR_SAMPLE_PNG)
                .unwrap()
                .starts_with(b"%PDF-1.5")
        );
    }
}
