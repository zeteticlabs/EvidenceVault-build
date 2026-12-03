//! Word `.docx`: the text of `word/document.xml` and the title from `docProps/core.xml`.

use std::io::{Cursor, Read};

use quick_xml::Reader;
use quick_xml::events::Event;
use vault_core::{DocumentKind, TextMethod};

use crate::Extracted;

const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

/// Largest uncompressed XML part read (guards against zip bombs).
const MAX_PART_BYTES: u64 = 200 * 1024 * 1024;

pub(crate) fn read(bytes: &[u8]) -> Extracted {
    let mut ex = Extracted::new(DocumentKind::Docx, Some(DOCX_MIME));
    let mut archive = match zip::ZipArchive::new(Cursor::new(bytes)) {
        Ok(archive) => archive,
        Err(e) => {
            ex.notes.push(format!(
                "Could not open this Word file (it may be damaged or not really a .docx): {e}"
            ));
            return ex;
        }
    };

    match read_part(&mut archive, "word/document.xml") {
        Ok(Some(xml)) => match body_text(&xml) {
            Ok(body) => {
                if body.has_deletions {
                    ex.notes.push(
                        "This Word file has tracked deletions; deleted words are not in the \
                         searchable text (the original file keeps them)."
                            .to_string(),
                    );
                }
                ex.text = Some(body.text);
                ex.text_method = TextMethod::Embedded;
            }
            Err(e) => ex
                .notes
                .push(format!("Could not read the text of this Word file: {e}")),
        },
        Ok(None) => ex.notes.push(
            "This file has no word/document.xml, so it is not a Word document; no text was read."
                .to_string(),
        ),
        Err(e) => ex
            .notes
            .push(format!("Could not read the text of this Word file: {e}")),
    }

    if let Ok(Some(core)) = read_part(&mut archive, "docProps/core.xml") {
        ex.title = core_title(&core);
    }
    ex
}

fn read_part(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<Option<String>, String> {
    let file = match archive.by_name(name) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut buf = Vec::new();
    file.take(MAX_PART_BYTES)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

struct Body {
    text: String,
    has_deletions: bool,
}

/// Paragraphs become lines; `w:tab` a tab; `w:br`/`w:cr` a line break. Only `w:t` runs are
/// text (field codes and deleted runs are not).
fn body_text(xml: &str) -> Result<Body, String> {
    let mut reader = Reader::from_str(xml);
    let mut text = String::new();
    let mut in_t = false;
    let mut has_deletions = false;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => match e.local_name().as_ref() {
                b"t" => in_t = true,
                b"del" => has_deletions = true,
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"tab" => text.push('\t'),
                b"br" | b"cr" => text.push('\n'),
                b"del" => has_deletions = true,
                _ => {}
            },
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"p" => text.push('\n'),
                _ => {}
            },
            Event::Text(e) if in_t => text.push_str(&e.decode().map_err(|e| e.to_string())?),
            Event::CData(e) if in_t => text.push_str(&e.decode().map_err(|e| e.to_string())?),
            Event::GeneralRef(e) if in_t => {
                if let Some(c) = e.resolve_char_ref().map_err(|e| e.to_string())? {
                    text.push(c);
                } else {
                    let name = e.decode().map_err(|e| e.to_string())?;
                    if let Some(s) = quick_xml::escape::resolve_predefined_entity(&name) {
                        text.push_str(s);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(Body {
        text,
        has_deletions,
    })
}

/// `dc:title` from `docProps/core.xml`.
fn core_title(xml: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    let mut in_title = false;
    let mut title = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) if e.name().as_ref() == b"dc:title" => in_title = true,
            Event::End(e) if e.name().as_ref() == b"dc:title" => break,
            Event::Text(e) if in_title => title.push_str(&e.decode().ok()?),
            Event::GeneralRef(e) if in_title => {
                if let Ok(Some(c)) = e.resolve_char_ref() {
                    title.push(c);
                } else if let Ok(name) = e.decode()
                    && let Some(s) = quick_xml::escape::resolve_predefined_entity(&name)
                {
                    title.push_str(s);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let title = title.trim().to_string();
    (!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_tabs_breaks_and_entities() {
        let xml = r#"<w:document xmlns:w="x"><w:body>
            <w:p><w:r><w:t>Pickup &amp; drop-off</w:t><w:tab/><w:t xml:space="preserve">at 5 </w:t></w:r></w:p>
            <w:p><w:r><w:t>Line</w:t><w:br/><w:t>two &#233;</w:t></w:r></w:p>
            <w:p><w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:r><w:instrText>PAGE</w:instrText></w:r></w:p>
        </w:body></w:document>"#;
        let body = body_text(xml).unwrap();
        assert_eq!(body.text, "Pickup & drop-off\tat 5 \nLine\ntwo é\n\n");
        assert!(body.has_deletions);
    }

    #[test]
    fn title_from_core_properties() {
        let xml = r#"<cp:coreProperties xmlns:cp="a" xmlns:dc="b"><dc:title>Plan &amp; notes</dc:title></cp:coreProperties>"#;
        assert_eq!(core_title(xml).as_deref(), Some("Plan & notes"));
    }

    #[test]
    fn not_a_zip_is_a_note() {
        let ex = read(b"definitely not a zip");
        assert!(ex.text.is_none());
        assert!(ex.notes[0].contains("Could not open"));
    }
}
