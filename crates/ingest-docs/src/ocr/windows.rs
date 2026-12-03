//! `Windows.Media.Ocr` text recognition. Pictures are decoded with `BitmapDecoder` (EXIF
//! orientation respected, scaled down to the engine's size limit); PDF pages are rendered with
//! `Windows.Data.Pdf` first. Offline: the OCR language packs live on the computer.
//!
//! Compiled only for Windows; built and tested on the Windows CI runner
//! (.github/workflows/windows.yml), including an OCR smoke test on a rendered picture.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
    ExifOrientationMode,
};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use super::{OcrError, PdfFacts, PdfOcr, pages_to_read};

/// `Some("Windows.Media.Ocr")` when Windows can recognize text in one of this user's languages
/// (an OCR language pack is installed); `None` otherwise, so documents get `TextMethod::None`
/// and the "cannot be read on this computer" note instead of a failure. Checked once.
pub(super) fn engine_name() -> Option<&'static str> {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    let available = *AVAILABLE.get_or_init(|| {
        // On its own thread: WinRT needs the apartment, and the caller may be a UI thread.
        std::thread::spawn(|| {
            let _apartment = Apartment::enter();
            engine().is_ok()
        })
        .join()
        .unwrap_or(false)
    });
    available.then_some("Windows.Media.Ocr")
}

/// PDF pages are rendered at this resolution (dots per inch); PDF page sizes are in DIPs
/// (1/96 inch).
const RENDER_DPI: f64 = 300.0;

/// Joins the multithreaded WinRT apartment on the worker thread, one OCR call at a time.
///
/// windows-rs caches activation factories process-wide. OCR runs on short-lived worker threads,
/// and when the last of them exited the MTA was torn down under those cached factories, so the
/// next OCR call crashed (STATUS_ACCESS_VIOLATION). `CoIncrementMTAUsage` keeps the MTA alive
/// for the whole process (the cookie is never given back), and the lock keeps WinRT OCR work
/// to one call at a time.
struct Apartment {
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl Apartment {
    fn enter() -> Self {
        static KEEP_MTA: OnceLock<()> = OnceLock::new();
        static LOCK: Mutex<()> = Mutex::new(());
        KEEP_MTA.get_or_init(|| {
            // SAFETY: no arguments; the cookie is deliberately leaked so the MTA lives as long
            // as the process.
            let _ = unsafe { CoIncrementMTAUsage() };
        });
        let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: plain apartment join on the current thread; failure (already in an STA) is
        // fine, the WinRT calls below report their own errors. Never left (see above).
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        Apartment {
            _one_at_a_time: guard,
        }
    }
}

fn plain(context: &str, e: windows::core::Error) -> OcrError {
    OcrError(format!("{context} ({})", e.message()))
}

fn engine() -> Result<OcrEngine, OcrError> {
    OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        OcrError(
            "Windows has no OCR language installed for this user's languages (Settings > Time \
             & language > Language)"
                .to_string(),
        )
    })
}

fn stream_from(bytes: &[u8]) -> windows::core::Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}

/// Decodes the picture in `stream` and recognizes its lines.
fn read_stream(
    engine: &OcrEngine,
    stream: &InMemoryRandomAccessStream,
) -> windows::core::Result<String> {
    let decoder = BitmapDecoder::CreateAsync(stream)?.join()?;
    let max = OcrEngine::MaxImageDimension()?;
    let (width, height) = (
        decoder.OrientedPixelWidth()?,
        decoder.OrientedPixelHeight()?,
    );
    let transform = BitmapTransform::new()?;
    if width > max || height > max {
        let scale = f64::from(max) / f64::from(width.max(height));
        transform.SetScaledWidth(((f64::from(width) * scale) as u32).max(1))?;
        transform.SetScaledHeight(((f64::from(height) * scale) as u32).max(1))?;
    }
    let bitmap = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        lines.push(line.Text()?.to_string());
    }
    Ok(lines.join("\n"))
}

pub(super) fn recognize_image(bytes: &[u8]) -> Result<String, OcrError> {
    if bytes.is_empty() {
        return Err(OcrError("the picture is empty".to_string()));
    }
    let _apartment = Apartment::enter();
    let engine = engine()?;
    let stream = stream_from(bytes).map_err(|e| plain("the picture could not be loaded", e))?;
    read_stream(&engine, &stream).map_err(|e| plain("the picture could not be read", e))
}

pub(super) fn recognize_pdf(
    bytes: &[u8],
    pages: Option<&[u32]>,
    max_pages: u32,
    stop: &AtomicBool,
    progress: &Sender<(u32, u32)>,
) -> Result<PdfOcr, OcrError> {
    let _apartment = Apartment::enter();
    let engine = engine()?;
    let stream = stream_from(bytes).map_err(|e| plain("the PDF could not be loaded", e))?;
    let document = PdfDocument::LoadFromStreamAsync(&stream)
        .and_then(|op| op.join())
        .map_err(|e| plain("Windows could not open it as a PDF", e))?;
    if document.IsPasswordProtected().unwrap_or(false) {
        return Err(OcrError("it is protected by a password".to_string()));
    }
    let page_count = document
        .PageCount()
        .map_err(|e| plain("the PDF's pages could not be counted", e))?;
    let max_side = f64::from(OcrEngine::MaxImageDimension().unwrap_or(2600));
    let (wanted, truncated) = pages_to_read(pages, page_count, max_pages);
    let total = u32::try_from(wanted.len()).unwrap_or(u32::MAX);

    let mut out = Vec::with_capacity(wanted.len());
    for (index, &page_number) in wanted.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let _ = progress.send((u32::try_from(index).unwrap_or(u32::MAX), total));
        let text = (|| -> windows::core::Result<String> {
            let page = document.GetPage(page_number - 1)?;
            let size = page.Size()?;
            let (w, h) = (f64::from(size.Width), f64::from(size.Height));
            let scale = (RENDER_DPI / 96.0).min(max_side / w.max(h).max(1.0));
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(((w * scale) as u32).max(1))?;
            options.SetDestinationHeight(((h * scale) as u32).max(1))?;
            let rendered = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&rendered, &options)?
                .join()?;
            rendered.Seek(0)?;
            read_stream(&engine, &rendered)
        })()
        .map_err(|e| plain("the page could not be read", e));
        out.push((page_number, text));
    }
    Ok(PdfOcr {
        page_count,
        pages: out,
        truncated,
    })
}

/// Page count and password state from `Windows.Data.Pdf`, which opens encrypted PDFs that
/// need no password (common for bank and school statements). It does not expose the document
/// info, so title and dates stay unknown. `None` when Windows cannot open the bytes (a PDF that
/// needs a password, or a damaged one).
pub(super) fn pdf_facts(bytes: &[u8]) -> Option<PdfFacts> {
    if bytes.is_empty() {
        return None;
    }
    let _apartment = Apartment::enter();
    let stream = stream_from(bytes).ok()?;
    let document = PdfDocument::LoadFromStreamAsync(&stream)
        .and_then(|op| op.join())
        .ok()?;
    Some(PdfFacts {
        page_count: document.PageCount().ok()?,
        encrypted: document.IsPasswordProtected().unwrap_or(false),
        locked: false,
        title: None,
        creation_date: None,
        mod_date: None,
    })
}
