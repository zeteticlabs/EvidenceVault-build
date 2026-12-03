//! Lays out the transcript with Typst and writes the PDF.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, Timelike};
use typst::foundations::{Bytes, Datetime, Label, Selector, Smart, Value};
use typst::introspection::{Introspector, MetadataElem};
use typst::utils::PicoStr;
use typst::visualize::{ExchangeFormat, RasterImage};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, Timestamp};
use vault_core::hash::sha256_bytes;
use vault_core::model::{Attachment, Sha256Hex};

use crate::exhibit::{ExhibitExtras, effective_input, packet_lookup};
use crate::view::{self, AttachmentFacts, ExhibitParts, ImageFile};
use crate::world::{
    EvidenceWorld, any_font_covers, asset_fonts_cover, emoji_font_covers, fonts_with,
};
use crate::{AttachmentOutcome, ExportError, ExportRequest, RenderedPdf, Result, TranscriptInput};

/// Label the template puts on one `metadata(index)` per message, to find its page.
const MESSAGE_LABEL: &str = "evmsg";

/// Renders the transcript as a Bates-numbered PDF exhibit.
///
/// `blobs` returns the bytes stored under a SHA-256 (the vault's `read_blob`), or `None`
/// when they are not available. Each image is checked against its digest before it is
/// shown; a mismatch is reported in the PDF and the image is left out.
///
/// The same input, request and blobs always give byte-identical PDFs.
///
/// This is [`render_exhibit_pdf`] with no packet and no documents.
pub fn render_transcript_pdf(
    input: &TranscriptInput,
    req: &ExportRequest,
    blobs: &dyn Fn(&Sha256Hex) -> Option<Vec<u8>>,
) -> Result<RenderedPdf> {
    render_exhibit_pdf(input, &ExhibitExtras::default(), req, blobs)
}

/// Renders an exhibit: the transcript (or, with [`ExhibitExtras::packet`], a tagged-exhibit
/// packet cut from it) plus the documents in `extras` listed on the cover.
///
/// In a packet, only the packet's messages (and their attachments and conversations) are
/// laid out; `message_bates`, the counts and the attachment references cover just those. A
/// packet naming a message that is not in `input`, or naming one twice, is an
/// [`ExportError::InvalidRequest`].
///
/// The same input, extras, request and blobs always give byte-identical PDFs.
pub fn render_exhibit_pdf(
    input: &TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    blobs: &dyn Fn(&Sha256Hex) -> Option<Vec<u8>>,
) -> Result<RenderedPdf> {
    let LaidOut {
        document,
        input,
        order,
        refs,
        facts,
        messages_with_unshown_characters,
    } = lay_out(input, extras, req, blobs)?;
    let input = input.as_ref();

    let options = PdfOptions {
        ident: Smart::Custom(format!(
            "ios-evidence-vault/{}/{}/{}",
            req.case_name, req.exhibit_label, req.bates_prefix
        )),
        creator: Smart::Custom(Some(format!("{} {}", req.tool_name, req.tool_version))),
        timestamp: pdf_timestamp(req),
        ..PdfOptions::default()
    };
    let bytes = typst_pdf::pdf(&document, &options).map_err(|diags| {
        let text: Vec<String> = diags.iter().map(|d| d.message.to_string()).collect();
        ExportError::Pdf(text.join("; "))
    })?;

    let page_count = u32::try_from(document.pages().len())
        .map_err(|_| ExportError::Pdf("too many pages".into()))?;
    let message_bates = message_pages(&document, input, &order, req)?;
    let attachments = refs
        .iter()
        .filter_map(|(ai, _)| {
            let att = &input.attachments[*ai];
            let f = facts[*ai].as_ref()?;
            Some(AttachmentOutcome {
                guid: att.guid.clone(),
                reference: f.reference.clone(),
                image_shown: f.image.is_some(),
                shown_sha256: f.image.as_ref().map(|i| shown_hash(&i.path)),
                status: f.status.clone(),
            })
        })
        .collect();

    Ok(RenderedPdf {
        sha256: sha256_bytes(&bytes),
        bates_first: req.bates_label(1),
        bates_last: req.bates_label(page_count.max(1)),
        page_count,
        bytes,
        message_bates,
        attachments,
        messages_with_unshown_characters,
    })
}

/// A compiled exhibit, before it is written as PDF.
pub(crate) struct LaidOut<'a> {
    /// The Typst document.
    pub(crate) document: PagedDocument,
    /// The transcript actually laid out (a packet's messages only).
    pub(crate) input: Cow<'a, TranscriptInput>,
    /// Message indexes of `input` in transcript order.
    order: Vec<usize>,
    /// Attachment indexes of `input` with their references.
    refs: Vec<(usize, String)>,
    /// Per-attachment facts, indexed like `input.attachments`.
    facts: Vec<Option<AttachmentFacts>>,
    /// Messages with characters no font can draw.
    messages_with_unshown_characters: usize,
}

/// Checks the request and packet, gathers and checks images, and compiles the Typst
/// document.
pub(crate) fn lay_out<'a>(
    input: &'a TranscriptInput,
    extras: &ExhibitExtras,
    req: &ExportRequest,
    blobs: &dyn Fn(&Sha256Hex) -> Option<Vec<u8>>,
) -> Result<LaidOut<'a>> {
    req.validate()?;
    let effective = effective_input(input, extras)?;
    let input = effective.as_ref();
    let order = view::sorted_order(&input.messages);

    // Gather image bytes and a status for every attachment, in reference order.
    let mut facts: Vec<Option<AttachmentFacts>> = vec![None; input.attachments.len()];
    let mut images: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut cache: HashMap<Sha256Hex, Option<Vec<u8>>> = HashMap::new();
    let refs = view::attachment_refs(input, &order);
    for (ai, reference) in &refs {
        let att = &input.attachments[*ai];
        let problem = input.attachment_problems.get(&att.guid);
        let (image, status) = prepare_image(att, problem, blobs, &mut cache, &mut images);
        facts[*ai] = Some(AttachmentFacts {
            reference: reference.clone(),
            image,
            status,
        });
    }

    // Characters of the message text that no font can draw are listed under their message,
    // so the exhibit never silently shows a blank box where the source had text.
    let fonts = fonts_with(&req.extra_fonts);
    let distinct: BTreeSet<char> = input
        .messages
        .iter()
        .flat_map(view::message_texts)
        .flat_map(str::chars)
        .filter(|c| !c.is_ascii() && view::needs_glyph(*c))
        .collect();
    let emoji_used = distinct
        .iter()
        .any(|&c| !asset_fonts_cover(c) && emoji_font_covers(c));
    let unshown: BTreeSet<char> = distinct
        .into_iter()
        .filter(|c| !any_font_covers(&fonts, *c))
        .collect();
    let messages_with_unshown_characters = input
        .messages
        .iter()
        .filter(|m| !view::unshown_in(m, &unshown).is_empty())
        .count();

    let by_guid = packet_lookup(extras);
    let parts = ExhibitParts {
        packet: extras.packet.as_ref(),
        by_guid: &by_guid,
        documents: &extras.documents,
        recordings: &extras.recordings,
        emoji_used,
    };
    let doc_view = view::build(input, req, &order, &facts, &unshown, &parts);
    let data = serde_json::to_vec(&doc_view)
        .map_err(|e| ExportError::Layout(format!("could not encode the document data: {e}")))?;

    let world = EvidenceWorld::new(
        data,
        images.into_iter().collect(),
        fonts,
        req.exported_at_utc,
        req.timezone,
    )?;
    let document: PagedDocument = typst::compile(&world).output.map_err(|diags| {
        let text: Vec<String> = diags.iter().map(|d| d.message.to_string()).collect();
        ExportError::Layout(text.join("; "))
    })?;

    // Drop memoized results older than a few compilations so a long-running app does not
    // keep growing (the same policy as Typst's own watch mode).
    typst::comemo::evict(10);

    Ok(LaidOut {
        document,
        input: effective,
        order,
        refs,
        facts,
        messages_with_unshown_characters,
    })
}

/// The SHA-256 an image's virtual path was named after (`/img/<sha256>.<ext>`).
fn shown_hash(path: &str) -> Sha256Hex {
    let name = path.trim_start_matches("/img/");
    let hash = name.split('.').next().unwrap_or(name);
    Sha256Hex(hash.to_string())
}

/// The PDF creation date: the export time, in UTC.
pub(crate) fn pdf_timestamp(req: &ExportRequest) -> Option<Timestamp> {
    let t = req.exported_at_utc;
    let dt = Datetime::from_ymd_hms(
        t.year(),
        u8::try_from(t.month()).ok()?,
        u8::try_from(t.day()).ok()?,
        u8::try_from(t.hour()).ok()?,
        u8::try_from(t.minute()).ok()?,
        u8::try_from(t.second()).ok()?,
    )?;
    Some(Timestamp::new_utc(dt))
}

/// Finds the image bytes for one attachment (its JPEG/PNG rendition first, then the
/// original), checks them against their SHA-256 and that Typst can decode them.
fn prepare_image(
    att: &Attachment,
    problem: Option<&String>,
    blobs: &dyn Fn(&Sha256Hex) -> Option<Vec<u8>>,
    cache: &mut HashMap<Sha256Hex, Option<Vec<u8>>>,
    images: &mut BTreeMap<String, Vec<u8>>,
) -> (Option<ImageFile>, String) {
    if let Some(problem) = problem {
        return (None, problem.clone());
    }
    if att.missing {
        return (None, "File not in source".to_string());
    }
    let looks_like_image = att
        .mime_type
        .as_deref()
        .is_some_and(|m| m.to_ascii_lowercase().starts_with("image/"))
        || att
            .uti
            .as_deref()
            .is_some_and(|u| u.contains("image") || u.contains("jpeg") || u.contains("png"));

    if !looks_like_image && att.rendition.is_none() {
        let status = if att.sha256.is_some() {
            "Listed with its SHA-256; not an image"
        } else {
            "Listed without a SHA-256: its bytes were not extracted"
        };
        return (None, status.to_string());
    }

    let mut candidates: Vec<&Sha256Hex> = Vec::new();
    if let Some(r) = &att.rendition {
        candidates.push(&r.sha256);
    }
    if let Some(h) = &att.sha256 {
        candidates.push(h);
    }
    if candidates.is_empty() {
        return (
            None,
            "Not extracted: no bytes were found for this file".to_string(),
        );
    }

    let mut saw_bytes = false;
    let mut mismatch = false;
    for hash in candidates {
        let bytes = cache
            .entry(hash.clone())
            .or_insert_with(|| blobs(hash))
            .clone();
        let Some(bytes) = bytes else { continue };
        saw_bytes = true;
        if sha256_bytes(&bytes) != *hash {
            mismatch = true;
            continue;
        }
        let Some(format) = ExchangeFormat::detect(&bytes) else {
            continue;
        };
        let ext = match format {
            ExchangeFormat::Png => "png",
            ExchangeFormat::Jpg => "jpg",
            ExchangeFormat::Gif => "gif",
            ExchangeFormat::Webp => "webp",
        };
        let Ok(raster) = RasterImage::plain(Bytes::new(bytes.clone()), format) else {
            continue;
        };
        let path = format!("/img/{}.{ext}", hash.0);
        let image = ImageFile {
            path: path.clone(),
            width_px: raster.width(),
            height_px: raster.height(),
        };
        images.insert(path, bytes);
        let status = if att.rendition.as_ref().is_some_and(|r| &r.sha256 == hash) {
            format!("Shown from its JPEG/PNG copy (SHA-256 {})", hash.0)
        } else {
            "Image shown".to_string()
        };
        return (Some(image), status);
    }

    let status = if mismatch {
        "Stored bytes do not match the recorded SHA-256; not shown"
    } else if !saw_bytes {
        "Bytes not available to this export"
    } else {
        "Image not shown: no JPEG/PNG copy this PDF can display"
    };
    (None, status.to_string())
}

/// Bates label of the page each message starts on.
fn message_pages(
    document: &PagedDocument,
    input: &TranscriptInput,
    order: &[usize],
    req: &ExportRequest,
) -> Result<BTreeMap<String, String>> {
    let label = Label::new(PicoStr::intern(MESSAGE_LABEL))
        .ok_or_else(|| ExportError::Layout("bad message label".into()))?;
    let introspector = document.introspector();
    let mut out = BTreeMap::new();
    for content in introspector.query(&Selector::Label(label)) {
        let Some(meta) = content.to_packed::<MetadataElem>() else {
            continue;
        };
        let Value::Int(pos) = meta.value else {
            continue;
        };
        let Some(&mi) = usize::try_from(pos).ok().and_then(|p| order.get(p)) else {
            continue;
        };
        let Some(page) = content.location().and_then(|loc| introspector.page(loc)) else {
            continue;
        };
        let page = u32::try_from(page.get()).unwrap_or(u32::MAX);
        out.insert(input.messages[mi].guid.clone(), req.bates_label(page));
    }
    Ok(out)
}
