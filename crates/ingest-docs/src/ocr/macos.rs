//! Apple Vision text recognition (accurate level, language correction on). Pictures go to
//! Vision as encoded bytes (it decodes them with ImageIO and honours EXIF orientation); PDF
//! pages are rendered with CoreGraphics into greyscale bitmaps first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGDataProvider,
    CGImage, CGImageAlphaInfo, CGPDFBox, CGPDFDictionary, CGPDFDictionaryRef, CGPDFDocument,
    CGPDFPage, CGPDFString, CGPDFStringRef,
};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};

use super::{OcrError, PdfFacts, PdfOcr, pages_to_read};

pub(super) fn engine_name() -> Option<&'static str> {
    Some("Apple Vision")
}

/// Pages are rendered at this resolution (dots per inch)...
const RENDER_DPI: f64 = 300.0;
/// ...unless the longer side would exceed this many pixels.
const MAX_SIDE_PX: f64 = 4200.0;

pub(super) fn recognize_image(bytes: &[u8]) -> Result<String, OcrError> {
    if bytes.is_empty() {
        return Err(OcrError("the picture is empty".to_string()));
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        let options = NSDictionary::<VNImageOption, AnyObject>::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );
        perform(&handler)
    })
}

pub(super) fn pdf_facts(bytes: &[u8]) -> Option<PdfFacts> {
    autoreleasepool(|_| {
        let data = CFData::from_bytes(bytes);
        let provider = CGDataProvider::with_cf_data(Some(&data))?;
        let document = CGPDFDocument::with_provider(Some(&provider))?;
        let encrypted = CGPDFDocument::is_encrypted(Some(&document));
        // CoreGraphics unlocks a PDF with an empty user password by itself.
        let locked = encrypted && !CGPDFDocument::is_unlocked(Some(&document));
        let page_count =
            u32::try_from(CGPDFDocument::number_of_pages(Some(&document))).unwrap_or(u32::MAX);
        let mut facts = PdfFacts {
            page_count,
            encrypted,
            locked,
            ..PdfFacts::default()
        };
        if !locked {
            let info = CGPDFDocument::info(Some(&document));
            facts.title = info_string(info, c"Title");
            facts.creation_date = info_string(info, c"CreationDate");
            facts.mod_date = info_string(info, c"ModDate");
        }
        Some(facts)
    })
}

/// A text string from the document info dictionary.
fn info_string(info: CGPDFDictionaryRef, key: &std::ffi::CStr) -> Option<String> {
    if info.is_null() {
        return None;
    }
    let mut value: CGPDFStringRef = std::ptr::null_mut();
    let key = std::ptr::NonNull::new(key.as_ptr().cast_mut())?;
    // SAFETY: `info` is the document's (non-null) info dictionary, owned by `document`, which
    // outlives this call; `key` is a NUL-terminated C string; `value` is a valid out pointer.
    let found = unsafe { CGPDFDictionary::string(info, key, &mut value) };
    if !found || value.is_null() {
        return None;
    }
    // SAFETY: `value` was just filled in by CoreGraphics and belongs to the same dictionary.
    let text = unsafe { CGPDFString::text_string(value) }?;
    let text = text.to_string();
    (!text.trim().is_empty()).then_some(text)
}

pub(super) fn recognize_pdf(
    bytes: &[u8],
    pages: Option<&[u32]>,
    max_pages: u32,
    stop: &AtomicBool,
    progress: &Sender<(u32, u32)>,
) -> Result<PdfOcr, OcrError> {
    let data = CFData::from_bytes(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data))
        .ok_or_else(|| OcrError("the PDF's bytes could not be loaded".to_string()))?;
    let document = CGPDFDocument::with_provider(Some(&provider))
        .ok_or_else(|| OcrError("macOS could not open it as a PDF".to_string()))?;
    if CGPDFDocument::is_encrypted(Some(&document)) && !CGPDFDocument::is_unlocked(Some(&document))
    {
        return Err(OcrError("it is protected by a password".to_string()));
    }
    let page_count =
        u32::try_from(CGPDFDocument::number_of_pages(Some(&document))).unwrap_or(u32::MAX);
    let (wanted, truncated) = pages_to_read(pages, page_count, max_pages);
    let total = u32::try_from(wanted.len()).unwrap_or(u32::MAX);

    let mut out = Vec::with_capacity(wanted.len());
    for (index, &page) in wanted.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // The receiver only goes away when the caller has stopped listening.
        let _ = progress.send((u32::try_from(index).unwrap_or(u32::MAX), total));
        let text = autoreleasepool(|_| {
            let image = render_page(&document, page)?;
            let options = NSDictionary::<VNImageOption, AnyObject>::new();
            // SAFETY: the options dictionary is empty, so its value types are trivially right.
            let handler = unsafe {
                VNImageRequestHandler::initWithCGImage_options(
                    VNImageRequestHandler::alloc(),
                    &image,
                    &options,
                )
            };
            perform(&handler)
        });
        out.push((page, text));
    }
    Ok(PdfOcr {
        page_count,
        pages: out,
        truncated,
    })
}

/// Runs one accurate text-recognition request and joins the best candidate of each line.
fn perform(handler: &VNImageRequestHandler) -> Result<String, OcrError> {
    let request: Retained<VNRecognizeTextRequest> = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);
    let as_request: &VNRequest = &request;
    let requests = NSArray::from_slice(&[as_request]);
    handler
        .performRequests_error(&requests)
        .map_err(|e| OcrError(e.localizedDescription().to_string()))?;
    let Some(observations) = request.results() else {
        return Ok(String::new());
    };
    let mut lines = Vec::with_capacity(observations.count());
    for observation in observations.iter() {
        if let Some(best) = observation.topCandidates(1).firstObject() {
            lines.push(best.string().to_string());
        }
    }
    Ok(lines.join("\n"))
}

/// Draws one page (crop box, page rotation applied) on white into a greyscale bitmap.
fn render_page(
    document: &CGPDFDocument,
    page_number: u32,
) -> Result<CFRetained<CGImage>, OcrError> {
    let page = CGPDFDocument::page(Some(document), page_number as usize)
        .ok_or_else(|| OcrError("the page could not be found".to_string()))?;
    let crop = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox);
    let quarter_turned = matches!(
        CGPDFPage::rotation_angle(Some(&page)).rem_euclid(360),
        90 | 270
    );
    let (width, height) = if quarter_turned {
        (crop.size.height, crop.size.width)
    } else {
        (crop.size.width, crop.size.height)
    };
    if !(width >= 1.0 && height >= 1.0) {
        return Err(OcrError("the page has no size".to_string()));
    }
    let scale = (RENDER_DPI / 72.0).min(MAX_SIDE_PX / width.max(height));
    let px_w = (width * scale).round().max(1.0) as usize;
    let px_h = (height * scale).round().max(1.0) as usize;

    let space = CGColorSpace::new_device_gray()
        .ok_or_else(|| OcrError("no greyscale colour space".to_string()))?;
    // SAFETY: a null data pointer asks CoreGraphics to allocate and own the pixel buffer;
    // 8-bit grey with no alpha is a supported bitmap format.
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            px_w,
            px_h,
            8,
            0,
            Some(&space),
            CGImageAlphaInfo::None.0,
        )
    }
    .ok_or_else(|| OcrError("could not make a bitmap to draw the page in".to_string()))?;

    CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
    CGContext::fill_rect(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(px_w as f64, px_h as f64),
        ),
    );
    CGContext::scale_ctm(Some(&context), scale, scale);
    let transform = CGPDFPage::drawing_transform(
        Some(&page),
        CGPDFBox::CropBox,
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height)),
        0,
        true,
    );
    CGContext::concat_ctm(Some(&context), transform);
    CGContext::draw_pdf_page(Some(&context), Some(&page));
    CGBitmapContextCreateImage(Some(&context))
        .ok_or_else(|| OcrError("could not finish drawing the page".to_string()))
}
