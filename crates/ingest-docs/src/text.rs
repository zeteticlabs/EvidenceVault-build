//! Plain text, Markdown and CSV.

use vault_core::{DocumentKind, TextMethod};

use crate::Extracted;

pub(crate) fn read(bytes: &[u8], kind: DocumentKind, mime: &str) -> Extracted {
    let mut ex = Extracted::new(kind, Some(mime));
    let (text, note) = decode_text(bytes);
    ex.notes.extend(note);
    ex.text = Some(text);
    ex.text_method = TextMethod::Embedded;
    ex
}

/// Decodes text as UTF-8 (BOM removed), UTF-16 when it starts with a UTF-16 byte-order mark,
/// and otherwise UTF-8 with unreadable bytes replaced (and a note saying so).
pub(crate) fn decode_text(bytes: &[u8]) -> (String, Option<String>) {
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return decode_utf8(rest);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    decode_utf8(bytes)
}

fn decode_utf8(bytes: &[u8]) -> (String, Option<String>) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), None),
        Err(_) => (
            String::from_utf8_lossy(bytes).into_owned(),
            Some(
                "Some characters were not valid UTF-8 and show as \u{FFFD} in the text; the \
                 original file is kept unchanged."
                    .to_string(),
            ),
        ),
    }
}

fn decode_utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> (String, Option<String>) {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| word(pair))
        .collect();
    let text: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    let note = (bytes.len() % 2 == 1 || text.contains(char::REPLACEMENT_CHARACTER)).then(|| {
        "Some characters could not be read and show as \u{FFFD} in the text; the original \
         file is kept unchanged."
            .to_string()
    });
    (text, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_bom_is_removed() {
        assert_eq!(decode_text(b"\xef\xbb\xbfhello").0, "hello");
    }

    #[test]
    fn utf16_le_is_decoded() {
        let bytes: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain("Hi é".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode_text(&bytes), ("Hi é".to_string(), None));
    }

    #[test]
    fn latin1_falls_back_with_a_note() {
        let (text, note) = decode_text(b"caf\xe9 at 5");
        assert_eq!(text, "caf\u{FFFD} at 5");
        assert!(note.is_some());
    }
}
