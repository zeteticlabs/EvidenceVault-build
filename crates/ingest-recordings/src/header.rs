//! What a file's header says: MP4 `mvhd` creation time and length, WAV length, dates in the
//! file's details (tags). Pure, on bytes already read; malformed input gives `None`.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::Tz;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey};
use symphonia::core::probe::Hint;

use crate::time::local_to_utc;

/// Seconds from 1904-01-01 (QuickTime epoch) to 1970-01-01.
const MAC_EPOCH_OFFSET: i64 = 2_082_844_800;
/// 2001-01-01T00:00:00Z: header times before this are treated as unknown.
const EARLIEST_UNIX: i64 = 978_307_200;

/// One ISO BMFF box: type and its payload range inside `bytes`.
struct BoxRef {
    kind: [u8; 4],
    body: std::ops::Range<usize>,
}

/// The boxes laid end to end in `bytes[range]`. Stops at the first box that does not fit.
fn boxes(bytes: &[u8], range: std::ops::Range<usize>) -> Vec<BoxRef> {
    let mut out = Vec::new();
    let mut at = range.start;
    while at + 8 <= range.end {
        let size32 = u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let kind = [bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]];
        let (header, size) = match size32 {
            0 => (8usize, (range.end - at) as u64),
            1 => {
                if at + 16 > range.end {
                    break;
                }
                let mut b = [0u8; 8];
                b.copy_from_slice(&bytes[at + 8..at + 16]);
                (16usize, u64::from_be_bytes(b))
            }
            n => (8usize, u64::from(n)),
        };
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        if size < header || at.checked_add(size).is_none_or(|end| end > range.end) {
            break;
        }
        out.push(BoxRef {
            kind,
            body: at + header..at + size,
        });
        at += size;
    }
    out
}

/// `(creation seconds since 1904, timescale, duration)` from `moov/mvhd`.
fn mvhd(bytes: &[u8]) -> Option<(u64, u32, u64)> {
    let moov = boxes(bytes, 0..bytes.len())
        .into_iter()
        .find(|b| &b.kind == b"moov")?;
    let mvhd = boxes(bytes, moov.body)
        .into_iter()
        .find(|b| &b.kind == b"mvhd")?;
    let body = &bytes[mvhd.body];
    let be32 = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(body.get(at..at + 4)?.try_into().ok()?))
    };
    let be64 = |at: usize| -> Option<u64> {
        Some(u64::from_be_bytes(body.get(at..at + 8)?.try_into().ok()?))
    };
    match *body.first()? {
        0 => Some((u64::from(be32(4)?), be32(12)?, u64::from(be32(16)?))),
        1 => Some((be64(4)?, be32(20)?, be64(24)?)),
        _ => None,
    }
}

/// MP4/M4A/MOV/QTA `moov/mvhd` creation time (seconds since 1904-01-01 UTC, version 0 or 1).
/// 0 or a time before 2001 is unknown.
pub fn mp4_creation_time(bytes: &[u8]) -> Option<DateTime<Utc>> {
    let (created, _, _) = mvhd(bytes)?;
    let unix = i64::try_from(created).ok()? - MAC_EPOCH_OFFSET;
    if unix < EARLIEST_UNIX {
        return None;
    }
    DateTime::from_timestamp(unix, 0)
}

/// Length from the container header: `mvhd` duration / timescale, WAV data size / byte rate,
/// else what the format reader declares (`n_frames / sample_rate`). `None` when unknown.
pub fn header_duration_ms(bytes: &[u8], extension: Option<&str>) -> Option<u64> {
    if let Some((_, scale, dur)) = mvhd(bytes) {
        if scale > 0 && dur > 0 && dur != u64::from(u32::MAX) && dur != u64::MAX {
            return Some(dur.saturating_mul(1000) / u64::from(scale));
        }
        return None;
    }
    if let Some(ms) = wav_duration_ms(bytes) {
        return Some(ms);
    }
    symphonia_duration_ms(bytes, extension)
}

/// RIFF/WAVE chunks: `(id, body)` of each top-level chunk after `WAVE` (body cut to what was
/// read; the declared size is returned too).
fn riff_chunks(bytes: &[u8]) -> Vec<([u8; 4], u32, &[u8])> {
    let mut out = Vec::new();
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return out;
    }
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let id = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        let start = at + 8;
        let end = start.saturating_add(size as usize).min(bytes.len());
        out.push((id, size, &bytes[start..end]));
        // Chunks are padded to an even size.
        let next = start as u64 + u64::from(size) + u64::from(size & 1);
        match usize::try_from(next) {
            Ok(n) if n > at => at = n,
            _ => break,
        }
    }
    out
}

fn wav_duration_ms(bytes: &[u8]) -> Option<u64> {
    let chunks = riff_chunks(bytes);
    let fmt = chunks.iter().find(|c| &c.0 == b"fmt ")?;
    let byte_rate = u32::from_le_bytes(fmt.2.get(8..12)?.try_into().ok()?);
    let data = chunks.iter().find(|c| &c.0 == b"data")?;
    if byte_rate == 0 || data.1 == u32::MAX {
        return None;
    }
    Some(u64::from(data.1) * 1000 / u64::from(byte_rate))
}

fn symphonia_duration_ms(bytes: &[u8], extension: Option<&str>) -> Option<u64> {
    let probed = probe(bytes, extension)?;
    let track = probed.format.default_track()?;
    let p = &track.codec_params;
    let rate = u64::from(p.sample_rate?);
    let frames = p.n_frames?;
    (rate > 0 && frames > 0).then(|| frames * 1000 / rate)
}

/// Probes `bytes` with symphonia, never panicking.
fn probe(bytes: &[u8], extension: Option<&str>) -> Option<symphonia::core::probe::ProbeResult> {
    let data = bytes.to_vec();
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(&ext.to_ascii_lowercase());
    }
    catch_unwind(AssertUnwindSafe(move || {
        let mss = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
        symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .ok()
    }))
    .ok()
    .flatten()
}

/// An embedded date with a time of day: ID3 `TDRC`/`TDRL`, Vorbis/FLAC/Opus `DATE`, RIFF
/// `INFO/ICRD`, BWF `bext` origination date and time. A date with no time of day is not
/// enough. A time without a zone is read in `tz`.
pub fn tag_time(bytes: &[u8], extension: Option<&str>, tz: Tz) -> Option<DateTime<Utc>> {
    if let Some(t) = riff_tag_time(bytes, tz) {
        return Some(t);
    }
    let mut probed = probe(bytes, extension)?;
    let mut found = None;
    let mut look = |rev: &MetadataRevision| {
        for tag in rev.tags() {
            let key = tag.key.to_ascii_uppercase();
            let wanted = matches!(
                tag.std_key,
                Some(StandardTagKey::Date | StandardTagKey::ReleaseDate)
            ) || matches!(key.as_str(), "TDRC" | "TDRL" | "DATE" | "ICRD");
            if wanted && found.is_none() {
                found = parse_tag_date(&tag.value.to_string(), tz);
            }
        }
    };
    if let Some(rev) = probed.metadata.get().as_ref().and_then(|m| m.current()) {
        look(rev);
    }
    if let Some(rev) = probed.format.metadata().current() {
        look(rev);
    }
    found
}

/// `ICRD` in `LIST/INFO`, or the BWF `bext` origination date and time.
fn riff_tag_time(bytes: &[u8], tz: Tz) -> Option<DateTime<Utc>> {
    for (id, _, body) in riff_chunks(bytes) {
        if &id == b"bext" && body.len() >= 338 {
            let date = String::from_utf8_lossy(&body[320..330]).to_string();
            let time = String::from_utf8_lossy(&body[330..338]).replace([':', '-', '.'], ":");
            if let Some(t) = parse_tag_date(&format!("{date} {time}"), tz) {
                return Some(t);
            }
        }
        if &id == b"LIST" && body.get(0..4) == Some(b"INFO") {
            let mut at = 4usize;
            while at + 8 <= body.len() {
                let sub = &body[at..at + 4];
                let size = u32::from_le_bytes(body[at + 4..at + 8].try_into().ok()?) as usize;
                let end = (at + 8).saturating_add(size).min(body.len());
                if sub == b"ICRD" {
                    let text = String::from_utf8_lossy(&body[at + 8..end]);
                    if let Some(t) = parse_tag_date(text.trim_end_matches('\0'), tz) {
                        return Some(t);
                    }
                }
                at = end + (size & 1);
            }
        }
    }
    None
}

/// `2025-03-14T18:02:00`, `2025-03-14 18:02[:SS]`, with an optional `Z` or `+hh:mm`; a bare
/// date (or year) gives `None`.
pub(crate) fn parse_tag_date(s: &str, tz: Tz) -> Option<DateTime<Utc>> {
    let s = s.trim().trim_end_matches('\0').trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    for f in [
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%z",
        "%Y-%m-%dT%H:%M%z",
    ] {
        if let Ok(t) = DateTime::parse_from_str(s, f) {
            return Some(t.with_timezone(&Utc));
        }
    }
    let s = s.trim_end_matches('Z');
    for f in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y:%m:%d %H:%M:%S",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            if n.date() < NaiveDate::from_ymd_opt(2001, 1, 1)? {
                return None;
            }
            return local_to_utc(n, tz);
        }
    }
    None
}
