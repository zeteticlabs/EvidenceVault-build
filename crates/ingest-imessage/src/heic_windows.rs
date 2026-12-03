//! HEIC to JPEG with the Windows image codecs (`Windows.Graphics.Imaging`), which read HEIC
//! when the free "HEIF Image Extensions" (and the HEVC codec) are installed, as they are on
//! most Windows 11 PCs. Compiled only for Windows; built on the Windows CI runner.

use std::sync::{Mutex, OnceLock};

use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HRESULT;

/// WIC has no decoder for the format: the HEIF/HEVC extensions are not installed.
const COMPONENT_NOT_FOUND: HRESULT = HRESULT(0x8898_2F50_u32 as i32);

/// What went wrong converting one picture.
pub(crate) enum HeicError {
    /// This PC cannot read HEIC at all (no codec).
    NoCodec,
    /// This picture could not be converted.
    Failed(String),
}

/// Decodes the HEIC `bytes` (turned upright) and encodes them as JPEG.
pub(crate) fn heic_to_jpeg_bytes(bytes: &[u8]) -> Result<Vec<u8>, HeicError> {
    // Keep the multithreaded WinRT apartment alive for the whole process (as the OCR code
    // does: a torn-down apartment under cached factories crashes the next call), and convert
    // one picture at a time.
    static KEEP_MTA: OnceLock<()> = OnceLock::new();
    static LOCK: Mutex<()> = Mutex::new(());
    KEEP_MTA.get_or_init(|| {
        // SAFETY: no arguments; the cookie is deliberately leaked so the MTA lives as long as
        // the process.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
    let _one_at_a_time = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: plain apartment join on the current thread; failure (already in an STA) is
    // fine, the WinRT calls below report their own errors.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    convert(bytes).map_err(|e| {
        if e.code() == COMPONENT_NOT_FOUND {
            HeicError::NoCodec
        } else {
            HeicError::Failed(format!("Windows could not convert it ({})", e.message()))
        }
    })
}

fn convert(bytes: &[u8]) -> windows::core::Result<Vec<u8>> {
    let input = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&input)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    input.Seek(0)?;

    let decoder = BitmapDecoder::CreateAsync(&input)?.join()?;
    let bitmap = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Ignore,
            &BitmapTransform::new()?,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )?
        .join()?;

    let output = InMemoryRandomAccessStream::new()?;
    let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::JpegEncoderId()?, &output)?.join()?;
    encoder.SetSoftwareBitmap(&bitmap)?;
    encoder.FlushAsync()?.join()?;

    let size = u32::try_from(output.Size()?).unwrap_or(u32::MAX);
    let reader = DataReader::CreateDataReader(&output.GetInputStreamAt(0)?)?;
    let loaded = reader.LoadAsync(size)?.join()?;
    let mut jpeg = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut jpeg)?;
    Ok(jpeg)
}
