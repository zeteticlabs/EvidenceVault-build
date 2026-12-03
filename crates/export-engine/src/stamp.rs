//! Bates stamps on the pages of an existing PDF, written as a new file with lopdf.
//!
//! Each page keeps its own content streams, untouched; the stamp is one more content stream
//! drawn after them. The page's original drawing is wrapped in `q … Q` and clipped to its old
//! visible area, so whatever graphics state it leaves behind cannot move or hide the stamp.
//! The stamp never covers the original: the visible page is made [`STRIP`] points taller at
//! its bottom edge *as displayed* (the page's `/Rotate` and its crop box or media box are taken
//! into account), and the stamp is drawn in that new blank strip. Rotated pages and mixed page
//! sizes get the stamp in the same visible corner.
//!
//! A digitally signed PDF (a DocuSign plan, a signed order) is still stamped, but any change
//! to the file makes PDF readers report the signature as broken; [`Stamped::was_signed`] says
//! so, and the caller notes that the signed original is kept unchanged.

use std::panic::{AssertUnwindSafe, catch_unwind};

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, Stream, dictionary};

/// Resource names of the stamp fonts; chosen so they cannot clash with a real document's.
const FONT_BOLD: &str = "EVBatesStampB";
const FONT_REGULAR: &str = "EVBatesStampR";
/// Size of the Bates number and of the case line, in points.
const BATES_SIZE: f64 = 9.0;
const LEFT_SIZE: f64 = 7.5;
/// Courier advance width, as a fraction of the font size (every glyph is the same width).
const COURIER_ADVANCE: f64 = 0.6;
/// Distance of the stamp from the left/right edges of the visible page.
const SIDE_MARGIN: f64 = 25.0;
/// Height of the blank strip added below the visible page for the stamp, in points.
pub(crate) const STRIP: f64 = 24.0;
/// Baseline of the stamp text, from the bottom of the strip.
const BASELINE: f64 = 8.0;

/// A stamped PDF.
pub(crate) struct Stamped {
    pub(crate) bytes: Vec<u8>,
    pub(crate) page_count: u32,
    /// The original was encrypted and opened with an empty password; the copy is saved
    /// without encryption.
    pub(crate) was_encrypted: bool,
    /// The original carries a digital signature, which the stamped copy no longer satisfies.
    pub(crate) was_signed: bool,
}

/// Stamps every page of `original`: `left` in the bottom-left corner and `bates(i)` (for the
/// 0-based page index `i`) in the bottom-right corner. Errors are plain-words reasons; a
/// panic inside the PDF library is caught and reported the same way.
pub(crate) fn stamp_pdf(
    original: &[u8],
    left: &str,
    bates: &dyn Fn(u32) -> String,
) -> Result<Stamped, String> {
    match catch_unwind(AssertUnwindSafe(|| stamp_inner(original, left, bates))) {
        Ok(result) => result,
        Err(_) => Err("the PDF library could not read this file".to_string()),
    }
}

fn stamp_inner(
    original: &[u8],
    left: &str,
    bates: &dyn Fn(u32) -> String,
) -> Result<Stamped, String> {
    let mut doc = Document::load_mem_with_options(original, LoadOptions::with_password(""))
        .or_else(|_| Document::load_mem(original))
        .map_err(|e| format!("the PDF could not be read ({e})"))?;
    if doc.is_encrypted() {
        doc.decrypt("")
            .map_err(|_| "the PDF is protected by a password".to_string())?;
    }
    let was_encrypted = doc.was_encrypted() || doc.is_encrypted();
    if doc.is_encrypted() {
        return Err("the PDF is protected by a password".to_string());
    }

    let was_signed = is_signed(&doc);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if pages.is_empty() {
        return Err("the PDF has no pages".to_string());
    }
    let page_count = u32::try_from(pages.len()).map_err(|_| "too many pages".to_string())?;

    let bold = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Courier-Bold",
        "Encoding" => "WinAnsiEncoding",
    });
    let regular = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Courier",
        "Encoding" => "WinAnsiEncoding",
    });

    for (index, &page_id) in pages.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| "too many pages".to_string())?;
        stamp_page(&mut doc, page_id, bold, regular, left, &bates(index))?;
    }

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| format!("the stamped copy could not be written ({e})"))?;

    // Read the result back: it must open and have every page.
    let check = Document::load_mem(&bytes)
        .map_err(|e| format!("the stamped copy did not open again ({e})"))?;
    if check.get_pages().len() != pages.len() {
        return Err("the stamped copy lost pages".to_string());
    }
    Ok(Stamped {
        bytes,
        page_count,
        was_encrypted,
        was_signed,
    })
}

/// True when the PDF carries a digital signature: the form says it has signatures
/// (`/SigFlags` bit 1), or any object is a signature field or signature dictionary.
fn is_signed(doc: &Document) -> bool {
    let sig_flags = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|r| resolve(doc, r))
        .and_then(|r| r.as_dict().ok())
        .and_then(|cat| cat.get(b"AcroForm").ok())
        .and_then(|f| resolve(doc, f))
        .and_then(|f| f.as_dict().ok())
        .and_then(|f| f.get(b"SigFlags").ok())
        .and_then(|f| resolve(doc, f))
        .and_then(number)
        .is_some_and(|f| (f as i64) & 1 == 1);
    let is_sig = |d: &Dictionary| {
        let name_is = |key: &[u8]| {
            d.get(key)
                .ok()
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"Sig")
        };
        name_is(b"FT") || (name_is(b"Type") && d.has(b"ByteRange"))
    };
    sig_flags
        || doc.objects.values().any(|o| match o {
            Object::Dictionary(d) => is_sig(d),
            _ => false,
        })
}

/// Follows a reference (once or a few times) to the object it names.
fn resolve<'a>(doc: &'a Document, mut obj: &'a Object) -> Option<&'a Object> {
    for _ in 0..8 {
        match obj {
            Object::Reference(id) => obj = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

/// A page attribute, inherited from the page tree when the page itself lacks it.
fn inherited(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut node = doc.get_dictionary(page_id).ok()?;
    for _ in 0..64 {
        if let Ok(value) = node.get(key) {
            return resolve(doc, value).cloned();
        }
        let parent = node.get(b"Parent").ok()?.as_reference().ok()?;
        node = doc.get_dictionary(parent).ok()?;
    }
    None
}

fn number(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(f64::from(*r)),
        _ => None,
    }
}

type PageBox = (f64, f64, f64, f64);

/// A page box (`CropBox`, `MediaBox`) as `[x0 y0 x1 y1]`, inherited if need be.
fn read_box(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<PageBox> {
    let Object::Array(items) = inherited(doc, page_id, key)? else {
        return None;
    };
    let n: Vec<f64> = items
        .iter()
        .filter_map(|o| resolve(doc, o).and_then(number))
        .collect();
    if n.len() != 4 {
        return None;
    }
    let (x0, x1) = (n[0].min(n[2]), n[0].max(n[2]));
    let (y0, y1) = (n[1].min(n[3]), n[1].max(n[3]));
    (x1 - x0 > 1.0 && y1 - y0 > 1.0).then_some((x0, y0, x1, y1))
}

/// `[x0 y0 x1 y1]` of the visible area: the crop box, else the media box, else US Letter.
fn page_box(doc: &Document, page_id: ObjectId) -> PageBox {
    read_box(doc, page_id, b"CropBox")
        .or_else(|| read_box(doc, page_id, b"MediaBox"))
        .unwrap_or((0.0, 0.0, 612.0, 792.0))
}

fn box_object((x0, y0, x1, y1): PageBox) -> Object {
    Object::Array(
        [x0, y0, x1, y1]
            .iter()
            .map(|&v| Object::Real(v as f32))
            .collect(),
    )
}

/// The page's rotation, normalised to 0, 90, 180 or 270.
fn rotation(doc: &Document, page_id: ObjectId) -> i64 {
    let r = inherited(doc, page_id, b"Rotate")
        .as_ref()
        .and_then(number)
        .map_or(0, |r| r as i64);
    let r = r.rem_euclid(360);
    if r % 90 == 0 { r } else { 0 }
}

fn stamp_page(
    doc: &mut Document,
    page_id: ObjectId,
    bold: ObjectId,
    regular: ObjectId,
    left: &str,
    bates: &str,
) -> Result<(), String> {
    let old = page_box(doc, page_id);
    let rotate = rotation(doc, page_id);
    // The visible page grows by STRIP at its bottom edge as displayed, which in the page's
    // own user space is a different side for each rotation.
    let (x0, y0, x1, y1) = match rotate {
        90 => (old.0, old.1, old.2 + STRIP, old.3),
        180 => (old.0, old.1, old.2, old.3 + STRIP),
        270 => (old.0 - STRIP, old.1, old.2, old.3),
        _ => (old.0, old.1 - STRIP, old.2, old.3),
    };
    let media = read_box(doc, page_id, b"MediaBox").unwrap_or(old);
    let media = (
        media.0.min(x0),
        media.1.min(y0),
        media.2.max(x1),
        media.3.max(y1),
    );
    // The matrix from the visible page (origin bottom-left, as the reader shows it) to the
    // page's own user space.
    let (w, h) = (x1 - x0, y1 - y0);
    let (vis_w, matrix) = match rotate {
        90 => (h, [0.0, 1.0, -1.0, 0.0, x1, y0]),
        180 => (w, [-1.0, 0.0, 0.0, -1.0, x1, y1]),
        270 => (h, [0.0, -1.0, 1.0, 0.0, x0, y1]),
        _ => (w, [1.0, 0.0, 0.0, 1.0, x0, y0]),
    };

    // Resources: the page's own (or inherited) dictionary, copied onto the page, with the
    // two stamp fonts added to its font dictionary.
    let mut resources = match inherited(doc, page_id, b"Resources") {
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::new(),
    };
    let mut fonts = match resources.get(b"Font").ok().and_then(|f| resolve(doc, f)) {
        Some(Object::Dictionary(d)) => d.clone(),
        _ => Dictionary::new(),
    };
    fonts.set(FONT_BOLD, Object::Reference(bold));
    fonts.set(FONT_REGULAR, Object::Reference(regular));
    resources.set("Font", Object::Dictionary(fonts));

    // Existing content streams, in order.
    let existing: Vec<Object> = {
        let page = doc
            .get_dictionary(page_id)
            .map_err(|_| "a page could not be read".to_string())?;
        match page.get(b"Contents").ok() {
            None => Vec::new(),
            Some(Object::Reference(id)) => match doc.get_object(*id) {
                Ok(Object::Array(items)) => items.clone(),
                Ok(_) => vec![Object::Reference(*id)],
                Err(_) => return Err("a page's content could not be read".to_string()),
            },
            Some(Object::Array(items)) => items.clone(),
            Some(_) => return Err("a page's content is in an unexpected form".to_string()),
        }
    };

    let bates_width = bates.chars().count() as f64 * COURIER_ADVANCE * BATES_SIZE;
    let bates_x = (vis_w - SIDE_MARGIN - bates_width).max(2.0);
    let room = bates_x - SIDE_MARGIN - 12.0;
    let max_left = (room / (COURIER_ADVANCE * LEFT_SIZE)).floor().max(0.0) as usize;
    let left = fit_chars(left, max_left);

    let mut ops = String::new();
    // Leading newline: some readers join content streams without a separator.
    ops.push_str("\nQ\nq\n");
    ops.push_str(&format!(
        "{} cm\n0 g 0 G\nBT\n0 Tr 0 Tc 0 Tw 100 Tz 0 Ts\n",
        nums(&matrix)
    ));
    let mut content = ops.into_bytes();
    if !left.is_empty() {
        content.extend_from_slice(
            format!(
                "/{FONT_REGULAR} {} Tf\n1 0 0 1 {} {} Tm\n",
                num(LEFT_SIZE),
                num(SIDE_MARGIN),
                num(BASELINE)
            )
            .as_bytes(),
        );
        content.extend_from_slice(&pdf_string(&left));
        content.extend_from_slice(b" Tj\n");
    }
    content.extend_from_slice(
        format!(
            "/{FONT_BOLD} {} Tf\n1 0 0 1 {} {} Tm\n",
            num(BATES_SIZE),
            num(bates_x),
            num(BASELINE)
        )
        .as_bytes(),
    );
    content.extend_from_slice(&pdf_string(bates));
    content.extend_from_slice(b" Tj\nET\nQ\n");

    // The original drawing is clipped to its old visible area, so nothing it drew outside
    // that area shows up in the new strip.
    let open = doc.add_object(Stream::new(
        Dictionary::new(),
        format!(
            "q\n{} re W n\n",
            nums(&[old.0, old.1, old.2 - old.0, old.3 - old.1])
        )
        .into_bytes(),
    ));
    let stamp = doc.add_object(Stream::new(Dictionary::new(), content));
    let mut contents = Vec::with_capacity(existing.len() + 2);
    contents.push(Object::Reference(open));
    contents.extend(existing);
    contents.push(Object::Reference(stamp));

    let page = doc
        .get_object_mut(page_id)
        .and_then(Object::as_dict_mut)
        .map_err(|_| "a page could not be changed".to_string())?;
    page.set("Resources", Object::Dictionary(resources));
    page.set("Contents", Object::Array(contents));
    page.set("MediaBox", box_object(media));
    page.set("CropBox", box_object((x0, y0, x1, y1)));
    Ok(())
}

/// Keeps at most `max` characters, ending in `...` when cut.
fn fit_chars(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_string();
    }
    if max < 4 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 3).collect();
    out.push_str("...");
    out
}

fn num(x: f64) -> String {
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

fn nums(xs: &[f64]) -> String {
    xs.iter().map(|x| num(*x)).collect::<Vec<_>>().join(" ")
}

/// A literal PDF string in WinAnsi encoding: ASCII and Latin-1 letters as they are, anything
/// else as `?` (the standard fonts carry no other glyphs).
pub(crate) fn pdf_string(s: &str) -> Vec<u8> {
    let mut out = vec![b'('];
    for c in s.chars() {
        let code = c as u32;
        match code {
            0x28 | 0x29 | 0x5C => {
                out.push(b'\\');
                out.push(code as u8);
            }
            0x20..=0x7E | 0xA0..=0xFF => out.push(code as u8),
            _ => out.push(b'?'),
        }
    }
    out.push(b')');
    out
}
