//! Audio decoding to 16 kHz mono `f32`, the input the speech model wants.
//!
//! Containers and codecs are pure Rust: symphonia reads WAV, AIFF, CAF, MP4/M4A, Ogg, Matroska,
//! ADTS AAC and MP3 (PCM, AAC, MP3, ALAC, FLAC, Vorbis, ADPCM); Opus packets (WhatsApp `.opus`
//! voice notes, iMessage `.caf` audio messages) are decoded with `opus-decoder`. The source file
//! is only read. A file that cannot be decoded gives [`TranscribeError::Unsupported`] or
//! [`TranscribeError::Decode`], never a panic.

use std::fs::File;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use opus_decoder::OpusDecoder;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CodecParameters, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::{Result, TranscribeError};

/// Sample rate of decoded audio.
pub const SAMPLE_RATE: u32 = 16_000;

/// Longest audio accepted (3 hours): about 700 MB of samples.
pub const MAX_DURATION_SECS: u64 = 3 * 60 * 60;

/// Decoded audio: 16 kHz mono samples in -1.0..=1.0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    pub samples: Vec<f32>,
    /// Damaged packets that could not be decoded and were left out.
    pub skipped_packets: u64,
    /// Length the file's header declares, when it declares one.
    pub declared_ms: Option<u64>,
    /// Time missing between packets: the container's timestamps jump past audio that was
    /// never delivered (e.g. a damaged Ogg page the reader dropped).
    pub missing_ms: u64,
}

impl Audio {
    /// Length in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / u64::from(SAMPLE_RATE)
    }

    /// True when part of the recording is missing from the samples: a damaged packet was
    /// skipped, or noticeably less sound came out than the file declares (more than half a
    /// second and more than 5% short; encoder padding is far below that).
    pub fn is_incomplete(&self) -> bool {
        let short = self.declared_ms.is_some_and(|declared| {
            let missing = declared.saturating_sub(self.duration_ms());
            missing > 500 && missing > declared / 20
        });
        self.skipped_packets > 0 || self.missing_ms > 0 || short
    }
}

/// Where the audio comes from: a file on this computer (opened read-only), or bytes already in
/// memory (e.g. a vault blob) with the original file's extension as a format hint.
#[derive(Clone, Debug)]
pub enum AudioInput {
    Path(std::path::PathBuf),
    Bytes {
        data: Vec<u8>,
        /// File extension without the dot (`"opus"`, `"caf"`, ...), if known.
        extension: Option<String>,
    },
}

/// Decodes `input` to 16 kHz mono. `cancel` is checked between packets.
pub fn decode(input: &AudioInput, cancel: &AtomicBool) -> Result<Audio> {
    match input {
        AudioInput::Path(p) => decode_file(p, cancel),
        AudioInput::Bytes { data, extension } => {
            decode_bytes(data.clone(), extension.as_deref(), cancel)
        }
    }
}

/// Decodes a file (opened read-only; never written).
pub fn decode_file(path: &Path, cancel: &AtomicBool) -> Result<Audio> {
    let file = File::open(path)?;
    let ext = path.extension().and_then(|e| e.to_str());
    decode_source(Box::new(file), ext, cancel)
}

/// Decodes bytes in memory. `extension` (without the dot) helps pick the format.
pub fn decode_bytes(data: Vec<u8>, extension: Option<&str>, cancel: &AtomicBool) -> Result<Audio> {
    if data.is_empty() {
        return Err(TranscribeError::Decode("the audio file is empty".into()));
    }
    decode_source(Box::new(Cursor::new(data)), extension, cancel)
}

fn decode_source(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    cancel: &AtomicBool,
) -> Result<Audio> {
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(&ext.to_ascii_lowercase());
    }
    // A malformed file must never take the app down: decoders are third-party code.
    match catch_unwind(AssertUnwindSafe(|| decode_inner(source, &hint, cancel))) {
        Ok(r) => r,
        Err(_) => Err(TranscribeError::Decode(
            "the audio file could not be read (it may be damaged)".into(),
        )),
    }
}

fn decode_inner(source: Box<dyn MediaSource>, hint: &Hint, cancel: &AtomicBool) -> Result<Audio> {
    let mss = MediaSourceStream::new(source, Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| match e {
            SymError::IoError(e) => {
                TranscribeError::Decode(format!("could not read the file: {e}"))
            }
            _ => {
                TranscribeError::Unsupported("this is not an audio format the app can read".into())
            }
        })?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| TranscribeError::Unsupported("the file has no audio track".into()))?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let mut out = Mono16k::new(cancel);
    out.declared_ms = match (params.n_frames, params.sample_rate) {
        (Some(frames), Some(rate)) if rate > 0 => Some(
            frames.saturating_sub(u64::from(params.delay.unwrap_or(0))) * 1000 / u64::from(rate),
        ),
        _ => None,
    };
    out.gaps.units_per_sec = match params.time_base {
        Some(tb) if tb.numer > 0 => u64::from(tb.denom) / u64::from(tb.numer),
        _ => params.sample_rate.map(u64::from).unwrap_or(0),
    };
    if params.codec == CODEC_TYPE_OPUS {
        decode_opus(&mut *format, track_id, &params, &mut out)?;
    } else {
        decode_symphonia(&mut *format, track_id, &params, &mut out)?;
    }
    out.finish()
}

/// Collects mono samples at the source rate and resamples them to 16 kHz as it goes.
struct Mono16k<'a> {
    cancel: &'a AtomicBool,
    resampler: Option<(u32, sherpa_onnx::LinearResampler)>,
    samples: Vec<f32>,
    max_samples: usize,
    skipped_packets: u64,
    declared_ms: Option<u64>,
    gaps: Gaps,
}

/// Finds jumps in packet timestamps (in the track's time base) where audio is missing.
#[derive(Default)]
struct Gaps {
    next_ts: Option<u64>,
    missing_units: u64,
    /// Time-base units per second.
    units_per_sec: u64,
}

impl Gaps {
    fn see(&mut self, packet: &symphonia::core::formats::Packet) {
        let (ts, dur) = (packet.ts(), packet.dur());
        if let Some(next) = self.next_ts {
            // A jump of more than 20 ms past the end of the previous packet.
            let slack = self.units_per_sec / 50;
            if ts > next.saturating_add(slack) {
                self.missing_units = self.missing_units.saturating_add(ts - next);
            }
        }
        self.next_ts = Some(ts.saturating_add(dur));
    }

    fn missing_ms(&self) -> u64 {
        if self.units_per_sec == 0 {
            return 0;
        }
        self.missing_units.saturating_mul(1000) / self.units_per_sec
    }
}

impl<'a> Mono16k<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Mono16k {
            cancel,
            resampler: None,
            samples: Vec::new(),
            skipped_packets: 0,
            declared_ms: None,
            gaps: Gaps::default(),
            max_samples: usize::try_from(MAX_DURATION_SECS * u64::from(SAMPLE_RATE))
                .unwrap_or(usize::MAX),
        }
    }

    /// Adds interleaved samples with `channels` channels at `rate` Hz.
    fn push(&mut self, interleaved: &[f32], channels: usize, rate: u32) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(TranscribeError::Cancelled);
        }
        if channels == 0 || rate == 0 {
            return Err(TranscribeError::Decode("the audio has no channels".into()));
        }
        let mono: Vec<f32> = if channels == 1 {
            interleaved.to_vec()
        } else {
            interleaved
                .chunks_exact(channels)
                .map(|f| f.iter().sum::<f32>() / channels as f32)
                .collect()
        };
        if rate == SAMPLE_RATE {
            self.samples.extend_from_slice(&mono);
        } else {
            if self.resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                let in_rate = i32::try_from(rate)
                    .map_err(|_| TranscribeError::Decode("unusual sample rate".into()))?;
                let rs = sherpa_onnx::LinearResampler::create(in_rate, SAMPLE_RATE as i32)
                    .ok_or_else(|| TranscribeError::Decode("unusual sample rate".into()))?;
                self.flush_resampler();
                self.resampler = Some((rate, rs));
            }
            if let Some((_, rs)) = &self.resampler {
                self.samples.extend(rs.resample(&mono, false));
            }
        }
        if self.samples.len() > self.max_samples {
            return Err(TranscribeError::TooLong(MAX_DURATION_SECS / 60));
        }
        Ok(())
    }

    fn flush_resampler(&mut self) {
        if let Some((_, rs)) = self.resampler.take() {
            self.samples.extend(rs.resample(&[], true));
        }
    }

    fn finish(mut self) -> Result<Audio> {
        self.flush_resampler();
        if self.samples.is_empty() {
            return Err(TranscribeError::Decode(
                "the file holds no sound that could be decoded".into(),
            ));
        }
        for s in &mut self.samples {
            *s = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        Ok(Audio {
            samples: self.samples,
            skipped_packets: self.skipped_packets,
            declared_ms: self.declared_ms,
            missing_ms: self.gaps.missing_ms(),
        })
    }
}

/// Reads packets until the end of the stream. Damaged packets are skipped and counted (the
/// transcript is then marked incomplete); if none decodes, the file is reported as damaged.
fn decode_symphonia(
    format: &mut dyn FormatReader,
    track_id: u32,
    params: &CodecParameters,
    out: &mut Mono16k<'_>,
) -> Result<()> {
    let mut decoder = symphonia::default::get_codecs()
        .make(params, &DecoderOptions::default())
        .map_err(|_| {
            TranscribeError::Unsupported("the audio codec in this file is not supported".into())
        })?;
    let mut buf: Option<SampleBuffer<f32>> = None;
    let (mut good, mut bad) = (0u64, 0u64);
    while let Some(packet) = next_packet(format)? {
        if packet.track_id() != track_id {
            continue;
        }
        out.gaps.see(&packet);
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let frames = decoded.capacity() as u64;
                let b = match &mut buf {
                    Some(b) if b.capacity() >= decoded.capacity() * spec.channels.count() => b,
                    _ => buf.insert(SampleBuffer::new(frames, spec)),
                };
                b.copy_interleaved_ref(decoded);
                out.push(b.samples(), spec.channels.count(), spec.rate)?;
                good += 1;
            }
            Err(SymError::DecodeError(_)) => bad += 1,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => bad += 1,
        }
    }
    if good == 0 && bad > 0 {
        return Err(TranscribeError::Decode(
            "the audio file is damaged (no part of it could be decoded)".into(),
        ));
    }
    out.skipped_packets += bad;
    Ok(())
}

/// Opus packets from an Ogg or CAF file, decoded straight to 16 kHz.
fn decode_opus(
    format: &mut dyn FormatReader,
    track_id: u32,
    params: &CodecParameters,
    out: &mut Mono16k<'_>,
) -> Result<()> {
    let channels = params.channels.map(|c| c.count()).unwrap_or(1);
    if !(1..=2).contains(&channels) {
        return Err(TranscribeError::Unsupported(format!(
            "Opus audio with {channels} channels is not supported"
        )));
    }
    let mut decoder = OpusDecoder::new(SAMPLE_RATE, channels)
        .map_err(|e| TranscribeError::Decode(format!("Opus decoder: {e:?}")))?;
    // Up to 120 ms per packet.
    let mut pcm = vec![0f32; (SAMPLE_RATE as usize / 1000) * 120 * channels];
    // Samples the encoder put in front of the sound (Ogg "pre-skip", counted at 48 kHz).
    let mut skip = params.delay.map(|d| d as usize / 3).unwrap_or(0) * channels;
    let (mut good, mut bad) = (0u64, 0u64);
    while let Some(packet) = next_packet(format)? {
        if packet.track_id() != track_id || packet.data.is_empty() {
            continue;
        }
        out.gaps.see(&packet);
        match decoder.decode_float(&packet.data, &mut pcm, false) {
            Ok(n) => {
                let len = (n * channels).min(pcm.len());
                let start = skip.min(len);
                skip -= start;
                out.push(&pcm[start..len], channels, SAMPLE_RATE)?;
                good += 1;
            }
            Err(_) => bad += 1,
        }
    }
    if good == 0 && bad > 0 {
        return Err(TranscribeError::Decode(
            "the Opus audio is damaged (no part of it could be decoded)".into(),
        ));
    }
    out.skipped_packets += bad;
    Ok(())
}

/// The next packet, or `None` at the end of the stream.
fn next_packet(format: &mut dyn FormatReader) -> Result<Option<symphonia::core::formats::Packet>> {
    match format.next_packet() {
        Ok(p) => Ok(Some(p)),
        Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(SymError::ResetRequired) => Ok(None),
        Err(e) => Err(TranscribeError::Decode(format!(
            "the audio file could not be read to the end: {e}"
        ))),
    }
}
