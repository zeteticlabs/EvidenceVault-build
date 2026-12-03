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
    decode_any(source, extension, None, cancel)
}

/// Decodes only `[start_ms, start_ms + len_ms)` of the audio in `source` (a file, a vault blob
/// reader wrapped in symphonia's `ReadOnlySource`, ...), decoding from the start and keeping
/// only that window, so a long recording is never held in memory whole. The samples are
/// exactly those of [`decode_bytes`] in that window; past the end gives no samples.
pub fn decode_window(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    start_ms: u64,
    len_ms: u64,
    cancel: &AtomicBool,
) -> Result<Audio> {
    let rate = u64::from(SAMPLE_RATE);
    let start = usize::try_from(start_ms * rate / 1000).unwrap_or(usize::MAX);
    let end = usize::try_from((start_ms + len_ms) * rate / 1000).unwrap_or(usize::MAX);
    decode_any(source, extension, Some((start, end)), cancel)
}

fn decode_any(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    window: Option<(usize, usize)>,
    cancel: &AtomicBool,
) -> Result<Audio> {
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(&ext.to_ascii_lowercase());
    }
    // A malformed file must never take the app down: decoders are third-party code.
    match catch_unwind(AssertUnwindSafe(|| {
        decode_inner(source, &hint, window, cancel)
    })) {
        Ok(r) => r,
        Err(_) => Err(TranscribeError::Decode(
            "the audio file could not be read (it may be damaged)".into(),
        )),
    }
}

fn decode_inner(
    source: Box<dyn MediaSource>,
    hint: &Hint,
    window: Option<(usize, usize)>,
    cancel: &AtomicBool,
) -> Result<Audio> {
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
    // Every audio track (a layered Voice Memos .qta has two): each is decoded on its own and
    // they are mixed, never silently only the first.
    let params: Vec<(u32, CodecParameters)> = format
        .tracks()
        .iter()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .map(|t| (t.id, t.codec_params.clone()))
        .collect();
    if params.is_empty() {
        return Err(TranscribeError::Unsupported(
            "the file has no audio track".into(),
        ));
    }
    if params.len() > MAX_TRACKS {
        return Err(TranscribeError::Unsupported(format!(
            "This recording has more sound layers than this app can mix ({}).",
            params.len()
        )));
    }
    let mut tracks = Vec::with_capacity(params.len());
    for (id, p) in &params {
        let mut out = Mono16k::new(cancel, window);
        out.declared_ms = match (p.n_frames, p.sample_rate) {
            (Some(frames), Some(rate)) if rate > 0 => Some(
                frames.saturating_sub(u64::from(p.delay.unwrap_or(0))) * 1000 / u64::from(rate),
            ),
            _ => None,
        };
        out.gaps.units_per_sec = match p.time_base {
            Some(tb) if tb.numer > 0 => u64::from(tb.denom) / u64::from(tb.numer),
            _ => p.sample_rate.map(u64::from).unwrap_or(0),
        };
        tracks.push(Track {
            id: *id,
            decoder: TrackDecoder::new(p)?,
            out,
            good: 0,
            bad: 0,
            ended: false,
        });
    }
    while let Some(packet) = next_packet(&mut *format)? {
        let Some(t) = tracks
            .iter_mut()
            .find(|t| t.id == packet.track_id() && !t.ended)
        else {
            continue;
        };
        match t.decoder.decode(&packet, &mut t.out)? {
            Decoded::Good => t.good += 1,
            Decoded::Bad => t.bad += 1,
            Decoded::Skip => {}
            Decoded::End => t.ended = true,
        }
        // A window is done once every track has produced its last sample.
        if window.is_some() && tracks.iter().all(|t| t.ended || t.out.past_window()) {
            break;
        }
    }
    let mut audios = Vec::with_capacity(tracks.len());
    for mut t in tracks {
        if t.good == 0 && t.bad > 0 {
            return Err(TranscribeError::Decode(
                "the audio file is damaged (no part of it could be decoded)".into(),
            ));
        }
        t.out.skipped_packets += t.bad;
        audios.push(t.out.finish()?);
    }
    Ok(mix(audios))
}

/// Most audio tracks mixed together.
const MAX_TRACKS: usize = 4;

/// Mixes decoded tracks to one: summed, then scaled by 1/tracks, as long as the longest.
fn mix(mut audios: Vec<Audio>) -> Audio {
    if audios.len() == 1 {
        return audios.remove(0);
    }
    let n = audios.len();
    let len = audios.iter().map(|a| a.samples.len()).max().unwrap_or(0);
    let mut samples = vec![0f32; len];
    for a in &audios {
        for (s, x) in samples.iter_mut().zip(&a.samples) {
            *s += x;
        }
    }
    let k = 1.0 / n as f32;
    for s in &mut samples {
        *s = (*s * k).clamp(-1.0, 1.0);
    }
    Audio {
        samples,
        skipped_packets: audios.iter().map(|a| a.skipped_packets).sum(),
        declared_ms: audios.iter().filter_map(|a| a.declared_ms).max(),
        missing_ms: audios.iter().map(|a| a.missing_ms).max().unwrap_or(0),
    }
}

/// One audio track being decoded.
struct Track<'a> {
    id: u32,
    decoder: TrackDecoder,
    out: Mono16k<'a>,
    good: u64,
    bad: u64,
    ended: bool,
}

enum Decoded {
    Good,
    Bad,
    /// Nothing to decode in this packet.
    Skip,
    /// The track's stream ended early.
    End,
}

/// A track's decoder: symphonia for most codecs, `opus-decoder` for Opus.
enum TrackDecoder {
    Symphonia {
        decoder: Box<dyn symphonia::core::codecs::Decoder>,
        buf: Option<SampleBuffer<f32>>,
    },
    Opus {
        decoder: Box<OpusDecoder>,
        pcm: Vec<f32>,
        channels: usize,
        /// Samples the encoder put in front of the sound (Ogg "pre-skip").
        skip: usize,
    },
}

impl TrackDecoder {
    fn new(params: &CodecParameters) -> Result<TrackDecoder> {
        if params.codec == CODEC_TYPE_OPUS {
            let channels = params.channels.map(|c| c.count()).unwrap_or(1);
            if !(1..=2).contains(&channels) {
                return Err(TranscribeError::Unsupported(format!(
                    "Opus audio with {channels} channels is not supported"
                )));
            }
            let decoder = OpusDecoder::new(SAMPLE_RATE, channels)
                .map_err(|e| TranscribeError::Decode(format!("Opus decoder: {e:?}")))?;
            return Ok(TrackDecoder::Opus {
                decoder: Box::new(decoder),
                // Up to 120 ms per packet.
                pcm: vec![0f32; (SAMPLE_RATE as usize / 1000) * 120 * channels],
                channels,
                // Counted at 48 kHz.
                skip: params.delay.map(|d| d as usize / 3).unwrap_or(0) * channels,
            });
        }
        let decoder = symphonia::default::get_codecs()
            .make(params, &DecoderOptions::default())
            .map_err(|_| {
                TranscribeError::Unsupported("the audio codec in this file is not supported".into())
            })?;
        Ok(TrackDecoder::Symphonia { decoder, buf: None })
    }

    /// Decodes one packet into `out`. Damaged packets are counted, not fatal.
    fn decode(
        &mut self,
        packet: &symphonia::core::formats::Packet,
        out: &mut Mono16k<'_>,
    ) -> Result<Decoded> {
        match self {
            TrackDecoder::Symphonia { decoder, buf } => {
                out.fill_gap(packet)?;
                match decoder.decode(packet) {
                    Ok(decoded) => {
                        let spec = *decoded.spec();
                        let frames = decoded.capacity() as u64;
                        let b = match buf {
                            Some(b)
                                if b.capacity() >= decoded.capacity() * spec.channels.count() =>
                            {
                                b
                            }
                            _ => buf.insert(SampleBuffer::new(frames, spec)),
                        };
                        b.copy_interleaved_ref(decoded);
                        out.push(b.samples(), spec.channels.count(), spec.rate)?;
                        Ok(Decoded::Good)
                    }
                    Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        Ok(Decoded::End)
                    }
                    Err(_) => {
                        out.silence(packet.dur())?;
                        Ok(Decoded::Bad)
                    }
                }
            }
            TrackDecoder::Opus {
                decoder,
                pcm,
                channels,
                skip,
            } => {
                if packet.data.is_empty() {
                    return Ok(Decoded::Skip);
                }
                out.fill_gap(packet)?;
                match decoder.decode_float(&packet.data, pcm, false) {
                    Ok(n) => {
                        let len = (n * *channels).min(pcm.len());
                        let start = (*skip).min(len);
                        *skip -= start;
                        out.push(&pcm[start..len], *channels, SAMPLE_RATE)?;
                        Ok(Decoded::Good)
                    }
                    Err(_) => {
                        out.silence(packet.dur())?;
                        Ok(Decoded::Bad)
                    }
                }
            }
        }
    }
}

/// Longest stretch of missing audio filled with silence (longer: a broken time stamp).
const MAX_FILL_SECS: u64 = 600;

/// Collects mono samples at the source rate and resamples them to 16 kHz as it goes.
struct Mono16k<'a> {
    cancel: &'a AtomicBool,
    resampler: Option<(u32, sherpa_onnx::LinearResampler)>,
    samples: Vec<f32>,
    /// Keep only samples `[start, end)` (16 kHz sample indexes), when set.
    window: Option<(usize, usize)>,
    /// 16 kHz samples produced so far (kept or not).
    seen: usize,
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
    /// Notes `packet`; returns the time-base units missing just before it (0 for none).
    fn see(&mut self, packet: &symphonia::core::formats::Packet) -> u64 {
        let (ts, dur) = (packet.ts(), packet.dur());
        let mut gap = 0;
        if let Some(next) = self.next_ts {
            // A jump of more than 20 ms past the end of the previous packet.
            let slack = self.units_per_sec / 50;
            if ts > next.saturating_add(slack) {
                gap = ts - next;
                self.missing_units = self.missing_units.saturating_add(gap);
            }
        }
        self.next_ts = Some(ts.saturating_add(dur));
        gap
    }

    fn missing_ms(&self) -> u64 {
        if self.units_per_sec == 0 {
            return 0;
        }
        self.missing_units.saturating_mul(1000) / self.units_per_sec
    }
}

impl<'a> Mono16k<'a> {
    fn new(cancel: &'a AtomicBool, window: Option<(usize, usize)>) -> Self {
        Mono16k {
            cancel,
            resampler: None,
            samples: Vec::new(),
            window,
            seen: 0,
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
            self.keep(mono);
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
                let out = rs.resample(&mono, false);
                self.keep(out);
            }
        }
        if self.seen > self.max_samples {
            return Err(TranscribeError::TooLong(MAX_DURATION_SECS / 60));
        }
        Ok(())
    }

    /// Fills a jump in the packet times before `packet` with silence, so every later sample
    /// keeps its true time in the file (transcript times, playback and the exhibit agree).
    fn fill_gap(&mut self, packet: &symphonia::core::formats::Packet) -> Result<()> {
        let gap = self.gaps.see(packet);
        self.silence(gap)
    }

    /// Appends `units` (in the track's time base) of silence: a damaged packet's length or a
    /// gap. Longer than [`MAX_FILL_SECS`] is taken for a broken time stamp and not filled.
    fn silence(&mut self, units: u64) -> Result<()> {
        let per_sec = self.gaps.units_per_sec;
        if units == 0 || per_sec == 0 || units / per_sec > MAX_FILL_SECS {
            return Ok(());
        }
        let n =
            usize::try_from(units.saturating_mul(u64::from(SAMPLE_RATE)) / per_sec).unwrap_or(0);
        self.flush_resampler();
        self.keep(vec![0.0; n]);
        if self.seen > self.max_samples {
            return Err(TranscribeError::TooLong(MAX_DURATION_SECS / 60));
        }
        Ok(())
    }

    /// Appends 16 kHz mono samples, keeping only those inside the window (when there is one).
    fn keep(&mut self, chunk: Vec<f32>) {
        let first = self.seen;
        self.seen += chunk.len();
        match self.window {
            None => self.samples.extend(chunk),
            Some((start, end)) => {
                let from = start.saturating_sub(first).min(chunk.len());
                let to = end.saturating_sub(first).min(chunk.len());
                if from < to {
                    self.samples.extend_from_slice(&chunk[from..to]);
                }
            }
        }
    }

    /// True once every sample of the window has been produced.
    fn past_window(&self) -> bool {
        self.window.is_some_and(|(_, end)| self.seen >= end)
    }

    fn flush_resampler(&mut self) {
        if let Some((_, rs)) = self.resampler.take() {
            let out = rs.resample(&[], true);
            self.keep(out);
        }
    }

    fn finish(mut self) -> Result<Audio> {
        self.flush_resampler();
        if self.samples.is_empty() && self.seen == 0 {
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

/// [`decode_window`] over any reader (a vault blob reader): wrapped as a read-only,
/// non-seekable source, so it is read once from the start and never held whole in memory.
pub fn decode_window_reader<R: std::io::Read + Send + Sync + 'static>(
    reader: R,
    extension: Option<&str>,
    start_ms: u64,
    len_ms: u64,
    cancel: &AtomicBool,
) -> Result<Audio> {
    decode_window(
        Box::new(symphonia::core::io::ReadOnlySource::new(reader)),
        extension,
        start_ms,
        len_ms,
        cancel,
    )
}

/// The codec of a recording's first audio track, as far as playback cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    Alac,
    Mp3,
    Opus,
    Vorbis,
    Flac,
    /// Integer or float PCM.
    Pcm,
    Other,
}

/// Probes `data` (the whole file) for the codec of its first audio track. `None` when it is
/// not audio the app can read. Never panics on a malformed file.
pub fn probe_codec(data: Vec<u8>, extension: Option<&str>) -> Option<AudioCodec> {
    use symphonia::core::codecs as c;
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(&ext.to_ascii_lowercase());
    }
    catch_unwind(AssertUnwindSafe(|| {
        let mss = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .ok()?;
        let codec = probed
            .format
            .tracks()
            .iter()
            .map(|t| t.codec_params.codec)
            .find(|&k| k != CODEC_TYPE_NULL)?;
        let pcm = [
            c::CODEC_TYPE_PCM_S16LE,
            c::CODEC_TYPE_PCM_S16BE,
            c::CODEC_TYPE_PCM_S24LE,
            c::CODEC_TYPE_PCM_S24BE,
            c::CODEC_TYPE_PCM_S32LE,
            c::CODEC_TYPE_PCM_S32BE,
            c::CODEC_TYPE_PCM_U8,
            c::CODEC_TYPE_PCM_F32LE,
            c::CODEC_TYPE_PCM_F32BE,
        ];
        Some(match codec {
            k if k == c::CODEC_TYPE_AAC => AudioCodec::Aac,
            k if k == c::CODEC_TYPE_ALAC => AudioCodec::Alac,
            k if k == c::CODEC_TYPE_MP3 => AudioCodec::Mp3,
            k if k == CODEC_TYPE_OPUS => AudioCodec::Opus,
            k if k == c::CODEC_TYPE_VORBIS => AudioCodec::Vorbis,
            k if k == c::CODEC_TYPE_FLAC => AudioCodec::Flac,
            k if pcm.contains(&k) => AudioCodec::Pcm,
            _ => AudioCodec::Other,
        })
    }))
    .ok()
    .flatten()
}

/// 16 kHz mono samples as a 16-bit PCM WAV file (for playback windows and test engines).
pub fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod fill_tests {
    use super::*;

    /// A damaged packet or a gap is filled with silence, so later samples keep their time.
    #[test]
    fn missing_audio_is_filled_with_silence() {
        let cancel = AtomicBool::new(false);
        let mut out = Mono16k::new(&cancel, None);
        out.gaps.units_per_sec = 16_000;
        out.push(&vec![0.5; 16_000], 1, SAMPLE_RATE).expect("push");
        // Half a second lost, then one more second.
        out.silence(8_000).expect("fill");
        out.push(&vec![0.5; 16_000], 1, SAMPLE_RATE).expect("push");
        let audio = out.finish().expect("finish");
        assert_eq!(audio.samples.len(), 40_000);
        assert!(audio.samples[16_000..24_000].iter().all(|s| *s == 0.0));
        assert_eq!(audio.samples[24_000], 0.5);
        // A broken time stamp (an hour) is not filled.
        let mut out = Mono16k::new(&cancel, None);
        out.gaps.units_per_sec = 16_000;
        out.silence(16_000 * 3_600).expect("skip");
        assert_eq!(out.seen, 0);
    }
}
