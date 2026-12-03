//! Who said each word, and suggestions from earlier confirmations. Pure logic, no models.
//!
//! - [`split_turns`] is a port of the owner's Sage app `SpeakerTurnSplitter.swift`: each WORD
//!   is labelled by the speaker span it falls in, short islands are folded into their
//!   neighbours, and a transcript segment is cut where the voice changes. Before this, a whole
//!   30-second piece went to whoever spoke most in it, so two people trading lines inside one
//!   piece collapsed into one speaker.
//! - [`match_voices`] and friends are a port of Sage's `VoiceMatcher.swift`: a voice's
//!   fingerprint (mean embedding) against the prints she confirmed in other recordings,
//!   greedy one-to-one, conservative threshold (a wrong match puts words in the wrong
//!   person's mouth; a missed one costs her one tap).

use std::collections::{BTreeMap, BTreeSet};

use vault_core::{SpeakerTurn, TranscriptSegment, VoiceSpan};

/// Words shorter than this whose voice differs from both neighbours (which agree with each
/// other) are speaker-separation noise and take their neighbours' voice.
pub const ISLAND_MAX_MS: u64 = 400;

/// Consecutive turns of one voice closer than this become one turn.
pub const TURN_JOIN_GAP_MS: u64 = 1_500;

/// Minimum cosine between a voice's fingerprint and one of a person's stored prints before
/// the app suggests the name. Pinned: lowering it is a deliberate, measured change.
pub const MATCH_THRESHOLD: f32 = 0.70;

/// One word with its time in the recording, from the speech model's token timestamps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// The voice whose span overlaps `[start_ms, end_ms]` the most; if none overlaps, the
/// nearest span by gap. `None` without spans.
pub fn best_voice(start_ms: u64, end_ms: u64, spans: &[VoiceSpan]) -> Option<u32> {
    let mut best: Option<(u32, u64)> = None;
    for s in spans {
        let overlap = end_ms
            .min(s.end_ms)
            .saturating_sub(start_ms.max(s.start_ms));
        if overlap > 0 && overlap > best.map_or(0, |b| b.1) {
            best = Some((s.voice, overlap));
        }
    }
    if let Some((v, _)) = best {
        return Some(v);
    }
    let mut nearest: Option<(u32, u64)> = None;
    for s in spans {
        let gap = if s.end_ms <= start_ms {
            start_ms - s.end_ms
        } else {
            s.start_ms.saturating_sub(end_ms)
        };
        if nearest.is_none_or(|n| gap < n.1) {
            nearest = Some((s.voice, gap));
        }
    }
    nearest.map(|n| n.0)
}

/// Folds short islands into their agreeing neighbours (Sage `smoothIslands`).
fn smooth_islands(words: &[&Word], labels: &[Option<u32>]) -> Vec<Option<u32>> {
    if labels.len() < 3 {
        return labels.to_vec();
    }
    let mut out = labels.to_vec();
    for i in 1..labels.len() - 1 {
        let prev = out[i - 1];
        let next = labels[i + 1];
        if prev.is_some()
            && prev == next
            && labels[i] != prev
            && words[i].end_ms.saturating_sub(words[i].start_ms) < ISLAND_MAX_MS
        {
            out[i] = prev;
        }
    }
    out
}

/// Splits transcript segments into speaker turns using `spans` (voices already numbered).
///
/// Words belong to the segment whose `[start_ms, end_ms)` holds their start. A segment that
/// stays one voice keeps its original text exactly; pieces get their words' text joined by
/// spaces. A segment without words falls back to the whole-segment [`best_voice`]. Without
/// spans every turn gets voice 0 ("one voice") and the text is untouched.
pub fn split_turns(
    segments: &[TranscriptSegment],
    words: &[Word],
    spans: &[VoiceSpan],
) -> Vec<SpeakerTurn> {
    let mut out = Vec::new();
    for seg in segments {
        if spans.is_empty() {
            out.push(SpeakerTurn {
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                voice: 0,
                text: seg.text.clone(),
            });
            continue;
        }
        let mine: Vec<&Word> = words
            .iter()
            .filter(|w| w.start_ms >= seg.start_ms && w.start_ms < seg.end_ms)
            .collect();
        if mine.is_empty() {
            out.push(SpeakerTurn {
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                voice: best_voice(seg.start_ms, seg.end_ms, spans).unwrap_or(0),
                text: seg.text.clone(),
            });
            continue;
        }
        let raw: Vec<Option<u32>> = mine
            .iter()
            .map(|w| best_voice(w.start_ms, w.end_ms, spans))
            .collect();
        let labels = smooth_islands(&mine, &raw);
        // Runs of one voice.
        let mut runs: Vec<(Option<u32>, Vec<&Word>)> = Vec::new();
        for (w, l) in mine.iter().zip(labels) {
            match runs.last_mut() {
                Some((v, ws)) if *v == l => ws.push(w),
                _ => runs.push((l, vec![w])),
            }
        }
        if runs.len() == 1 {
            out.push(SpeakerTurn {
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                voice: runs[0].0.unwrap_or(0),
                text: seg.text.clone(),
            });
            continue;
        }
        for (v, ws) in runs {
            let first = ws[0];
            let last = ws[ws.len() - 1];
            out.push(SpeakerTurn {
                start_ms: first.start_ms,
                end_ms: last.end_ms.max(first.start_ms),
                voice: v.unwrap_or(0),
                text: ws
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            });
        }
    }
    out
}

/// Joins consecutive turns of the same voice whose gap is under [`TURN_JOIN_GAP_MS`] (texts
/// joined by a space).
pub fn join_turns(turns: Vec<SpeakerTurn>) -> Vec<SpeakerTurn> {
    let mut out: Vec<SpeakerTurn> = Vec::with_capacity(turns.len());
    for t in turns {
        if let Some(last) = out.last_mut()
            && last.voice == t.voice
            && t.start_ms.saturating_sub(last.end_ms) < TURN_JOIN_GAP_MS
        {
            last.end_ms = last.end_ms.max(t.end_ms);
            if !t.text.is_empty() {
                if !last.text.is_empty() {
                    last.text.push(' ');
                }
                last.text.push_str(&t.text);
            }
            continue;
        }
        out.push(t);
    }
    out
}

/// Diarizer speaker ids -> voices 1.. in order of first appearance. `spans` are
/// `(start_ms, end_ms, speaker id)`; the result is sorted by start.
pub fn renumber_by_first_appearance(spans: &[(u64, u64, i32)]) -> Vec<VoiceSpan> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| (s.0, s.1));
    let mut names: BTreeMap<i32, u32> = BTreeMap::new();
    sorted
        .into_iter()
        .map(|(start_ms, end_ms, id)| {
            let next = names.len() as u32 + 1;
            let voice = *names.entry(id).or_insert(next);
            VoiceSpan {
                start_ms,
                end_ms,
                voice,
            }
        })
        .collect()
}

/// One voice after merging: `(voice, speech_ms, fingerprint)`.
pub type MergedVoice = (u32, u64, Vec<f32>);

/// Merges voices whose fingerprints score cosine >= `min_cosine`, the most alike pair first,
/// the merged fingerprint being the speech-time-weighted mean, until no pair qualifies; then
/// renumbers voices 1.. by first appearance. `centroids` are by the spans' voice numbers (a
/// voice without one is never merged). Returns the spans (sorted by start) and, per new voice,
/// its speech time and fingerprint (empty when it had none).
pub fn merge_voices(
    spans: &[VoiceSpan],
    centroids: &BTreeMap<u32, Vec<f32>>,
    min_cosine: f32,
) -> (Vec<VoiceSpan>, Vec<MergedVoice>) {
    // voice -> (fingerprint, speech time)
    let mut groups: BTreeMap<u32, (Vec<f32>, u64)> = BTreeMap::new();
    let ids: BTreeSet<u32> = spans.iter().map(|s| s.voice).collect();
    for v in &ids {
        groups.insert(
            *v,
            (
                centroids.get(v).cloned().unwrap_or_default(),
                speech_ms(spans, *v),
            ),
        );
    }
    let mut into: BTreeMap<u32, u32> = ids.iter().map(|v| (*v, *v)).collect();
    loop {
        let keys: Vec<u32> = groups.keys().copied().collect();
        let mut best: Option<(f32, u32, u32)> = None;
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                let s = cosine(&groups[a].0, &groups[b].0);
                if s >= min_cosine && best.is_none_or(|x| s > x.0) {
                    best = Some((s, *a, *b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        let (cb, wb) = groups.remove(&b).unwrap_or_default();
        if let Some((ca, wa)) = groups.get_mut(&a) {
            let total = (*wa + wb).max(1) as f32;
            let (fa, fb) = if *wa + wb == 0 {
                (0.5, 0.5)
            } else {
                (*wa as f32 / total, wb as f32 / total)
            };
            for (x, y) in ca.iter_mut().zip(&cb) {
                *x = *x * fa + y * fb;
            }
            *wa += wb;
        }
        for target in into.values_mut() {
            if *target == b {
                *target = a;
            }
        }
    }
    let merged: Vec<(u64, u64, i32)> = spans
        .iter()
        .map(|s| {
            (
                s.start_ms,
                s.end_ms,
                i32::try_from(into.get(&s.voice).copied().unwrap_or(s.voice)).unwrap_or(i32::MAX),
            )
        })
        .collect();
    let renumbered = renumber_by_first_appearance(&merged);
    // Old merged id -> new number.
    let mut sorted = merged.clone();
    sorted.sort_by_key(|s| (s.0, s.1));
    let mut new_of: BTreeMap<u32, u32> = BTreeMap::new();
    for (s, r) in sorted.iter().zip(&renumbered) {
        new_of
            .entry(u32::try_from(s.2).unwrap_or(0))
            .or_insert(r.voice);
    }
    let mut voices: Vec<(u32, u64, Vec<f32>)> = new_of
        .iter()
        .map(|(old, new)| {
            let c = groups.get(old).map(|g| g.0.clone()).unwrap_or_default();
            (*new, speech_ms(&renumbered, *new), c)
        })
        .collect();
    voices.sort_by_key(|v| v.0);
    (renumbered, voices)
}

/// Builds the stored separation: turns split by word and joined, clips per voice.
pub fn build_separation(
    duration_ms: u64,
    spans: Vec<VoiceSpan>,
    voices: Vec<(u32, u64, Vec<f32>)>,
    turns: Vec<SpeakerTurn>,
    cluster_threshold: f32,
    merge_cosine: f32,
) -> vault_core::SpeakerSeparation {
    let voices = voices
        .into_iter()
        .map(|(voice, speech, centroid)| vault_core::SeparatedVoice {
            voice,
            speech_ms: speech,
            clips: clips_for(&turns, voice),
            centroid,
        })
        .collect();
    vault_core::SpeakerSeparation {
        duration_ms,
        voices,
        spans,
        turns,
        cluster_threshold,
        merge_cosine,
    }
}

// ------------------------------------------------------------------ voice matching

/// Cosine similarity; 0 for mismatched lengths, empty or zero vectors.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 {
        return 0.0;
    }
    let s = dot / (na.sqrt() * nb.sqrt());
    if s.is_finite() { s } else { 0.0 }
}

/// Element-wise mean of the vectors as long as the first non-empty one; others are skipped.
pub fn mean_embedding(v: &[Vec<f32>]) -> Option<Vec<f32>> {
    let first = v.iter().find(|x| !x.is_empty())?;
    let mut sum = vec![0f32; first.len()];
    let mut n = 0usize;
    for x in v.iter().filter(|x| x.len() == first.len()) {
        for (s, y) in sum.iter_mut().zip(x) {
            *s += y;
        }
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let k = 1.0 / n as f32;
    Some(sum.into_iter().map(|s| s * k).collect())
}

/// Mean embedding per voice from `(voice, embedding)` pairs.
pub fn voice_centroids(pairs: &[(u32, Vec<f32>)]) -> BTreeMap<u32, Vec<f32>> {
    let mut grouped: BTreeMap<u32, Vec<Vec<f32>>> = BTreeMap::new();
    for (v, e) in pairs {
        grouped.entry(*v).or_default().push(e.clone());
    }
    grouped
        .into_iter()
        .filter_map(|(v, es)| mean_embedding(&es).map(|m| (v, m)))
        .collect()
}

/// Everything she confirmed for one person (or for herself): `who_key` is `"me"` or
/// `"handle:<key>"`.
#[derive(Clone, Debug, PartialEq)]
pub struct VoicePrintGroup {
    pub who_key: String,
    pub embeddings: Vec<Vec<f32>>,
}

/// Groups stored prints by person.
pub fn group_prints(prints: &[vault_core::VoicePrint]) -> Vec<VoicePrintGroup> {
    let mut by: BTreeMap<&str, Vec<Vec<f32>>> = BTreeMap::new();
    for p in prints {
        by.entry(p.who_key.as_str())
            .or_default()
            .push(p.embedding.clone());
    }
    by.into_iter()
        .map(|(who, embeddings)| VoicePrintGroup {
            who_key: who.to_string(),
            embeddings,
        })
        .collect()
}

/// One accepted suggestion.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceMatch {
    pub voice: u32,
    pub who_key: String,
    pub score: f32,
}

fn group_score(centroid: &[f32], g: &VoicePrintGroup) -> f32 {
    g.embeddings
        .iter()
        .map(|e| cosine(centroid, e))
        .fold(0f32, f32::max)
}

/// Greedy one-to-one matching, highest score first (ties by voice, then `who_key`); nothing
/// under `threshold`. A group's score is the best of its prints. Two voices that both resemble
/// one person: only the better one gets the suggestion (lookalike voices stay split).
pub fn match_voices(
    voices: &BTreeMap<u32, Vec<f32>>,
    prints: &[VoicePrintGroup],
    threshold: f32,
) -> Vec<VoiceMatch> {
    let mut cands = Vec::new();
    for (v, c) in voices {
        for g in prints {
            let s = group_score(c, g);
            if s >= threshold {
                cands.push(VoiceMatch {
                    voice: *v,
                    who_key: g.who_key.clone(),
                    score: s,
                });
            }
        }
    }
    cands.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.voice.cmp(&b.voice))
            .then(a.who_key.cmp(&b.who_key))
    });
    let mut used_v = BTreeSet::new();
    let mut used_w = BTreeSet::new();
    let mut out = Vec::new();
    for c in cands {
        if used_v.contains(&c.voice) || used_w.contains(&c.who_key) {
            continue;
        }
        used_v.insert(c.voice);
        used_w.insert(c.who_key.clone());
        out.push(c);
    }
    out
}

/// Where `voice` speaks: its longest spans first until `max_ms` is covered, returned in
/// recording order. Zero-length spans never count.
pub fn sample_ranges(spans: &[VoiceSpan], voice: u32, max_ms: u64) -> Vec<(u64, u64)> {
    let mut mine: Vec<&VoiceSpan> = spans
        .iter()
        .filter(|s| s.voice == voice && s.end_ms > s.start_ms)
        .collect();
    mine.sort_by(|a, b| {
        (b.end_ms - b.start_ms)
            .cmp(&(a.end_ms - a.start_ms))
            .then(a.start_ms.cmp(&b.start_ms))
    });
    let mut picked = Vec::new();
    let mut total = 0u64;
    for s in mine {
        if total >= max_ms {
            break;
        }
        picked.push((s.start_ms, s.end_ms));
        total += s.end_ms - s.start_ms;
    }
    picked.sort_unstable();
    picked
}

/// Concatenates the samples inside `ranges` (milliseconds) of a 16 kHz buffer; ranges past
/// the end are clipped.
pub fn slice(samples: &[f32], ranges: &[(u64, u64)]) -> Vec<f32> {
    slice_at(samples, ranges, 16_000)
}

fn slice_at(samples: &[f32], ranges: &[(u64, u64)], rate: u64) -> Vec<f32> {
    let mut out = Vec::new();
    for &(a, b) in ranges {
        let start = usize::try_from(a * rate / 1000)
            .unwrap_or(usize::MAX)
            .min(samples.len());
        let end = usize::try_from(b * rate / 1000)
            .unwrap_or(usize::MAX)
            .min(samples.len());
        if end > start {
            out.extend_from_slice(&samples[start..end]);
        }
    }
    out
}

// ------------------------------------------------------------------ clips

/// Longest clip, in milliseconds.
pub const CLIP_MAX_MS: u64 = 8_000;
/// Shortest turn a clip is taken from.
pub const CLIP_MIN_TURN_MS: u64 = 2_000;
/// Clips of one voice start at least this far apart.
pub const CLIP_SPACING_MS: u64 = 30_000;

/// Up to 3 clips of at most 8 s for `voice`, each inside one of its turns of at least 2 s
/// (longest turns first, at least 30 s apart); a voice with no such turn gets its longest turn
/// cut to 8 s.
pub fn clips_for(turns: &[SpeakerTurn], voice: u32) -> Vec<(u64, u64)> {
    let mut mine: Vec<&SpeakerTurn> = turns
        .iter()
        .filter(|t| t.voice == voice && t.end_ms > t.start_ms)
        .collect();
    mine.sort_by(|a, b| {
        (b.end_ms - b.start_ms)
            .cmp(&(a.end_ms - a.start_ms))
            .then(a.start_ms.cmp(&b.start_ms))
    });
    let mut out: Vec<(u64, u64)> = Vec::new();
    for t in &mine {
        if t.end_ms - t.start_ms < CLIP_MIN_TURN_MS {
            continue;
        }
        if out
            .iter()
            .any(|c| c.0.abs_diff(t.start_ms) < CLIP_SPACING_MS)
        {
            continue;
        }
        out.push((t.start_ms, t.end_ms.min(t.start_ms + CLIP_MAX_MS)));
        if out.len() == 3 {
            break;
        }
    }
    if out.is_empty()
        && let Some(t) = mine.first()
    {
        out.push((t.start_ms, t.end_ms.min(t.start_ms + CLIP_MAX_MS)));
    }
    out
}

/// Speech time per voice from its spans (overlaps inside one voice counted once).
pub fn speech_ms(spans: &[VoiceSpan], voice: u32) -> u64 {
    let mut mine: Vec<(u64, u64)> = spans
        .iter()
        .filter(|s| s.voice == voice)
        .map(|s| (s.start_ms, s.end_ms))
        .collect();
    mine.sort_unstable();
    let mut total = 0;
    let mut cur: Option<(u64, u64)> = None;
    for (a, b) in mine {
        match cur {
            Some((ca, cb)) if a <= cb => cur = Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                total += cb - ca;
                cur = Some((a, b));
            }
            None => cur = Some((a, b)),
        }
    }
    if let Some((a, b)) = cur {
        total += b - a;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f64, end: f64) -> Word {
        Word {
            start_ms: (start * 1000.0).round() as u64,
            end_ms: (end * 1000.0).round() as u64,
            text: text.into(),
        }
    }

    fn seg(text: &str, start: f64, dur: f64) -> TranscriptSegment {
        TranscriptSegment {
            start_ms: (start * 1000.0).round() as u64,
            end_ms: ((start + dur) * 1000.0).round() as u64,
            text: text.into(),
        }
    }

    fn span(start: f64, end: f64, voice: u32) -> VoiceSpan {
        VoiceSpan {
            start_ms: (start * 1000.0).round() as u64,
            end_ms: (end * 1000.0).round() as u64,
            voice,
        }
    }

    // ---- Sage SpeakerTurnSplitterTests, ported one for one.

    #[test]
    fn alternating_speakers_inside_one_chunk_are_split() {
        let words = [
            w("Did", 0.2, 0.4),
            w("the", 0.4, 0.5),
            w("build", 0.5, 0.9),
            w("pass?", 0.9, 1.4),
            w("Yes,", 2.0, 2.4),
            w("all", 2.4, 2.6),
            w("green.", 2.6, 3.1),
            w("Great,", 4.0, 4.5),
            w("ship", 4.5, 4.8),
            w("it.", 4.8, 5.0),
        ];
        let s = seg(
            "Did the build pass? Yes, all green. Great, ship it.",
            0.0,
            15.0,
        );
        let spans = [span(0.0, 1.6, 1), span(1.8, 3.3, 2), span(3.8, 5.2, 1)];
        let out = split_turns(&[s], &words, &spans);
        assert_eq!(out.iter().map(|t| t.voice).collect::<Vec<_>>(), [1, 2, 1]);
        assert_eq!(
            out.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            ["Did the build pass?", "Yes, all green.", "Great, ship it."]
        );
        assert_eq!((out[1].start_ms, out[1].end_ms), (2_000, 3_100));
    }

    #[test]
    fn single_speaker_segment_keeps_original_text() {
        let words = [w("sage", 0.0, 0.3), w("rocks", 0.3, 0.7)];
        let out = split_turns(
            &[seg("Sage rocks.", 0.0, 1.0)],
            &words,
            &[span(0.0, 2.0, 1)],
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "Sage rocks.");
        assert_eq!(out[0].voice, 1);
    }

    #[test]
    fn short_island_is_folded_into_surrounding_speaker() {
        let words = [
            w("we", 0.0, 0.3),
            w("should", 0.3, 0.6),
            w("go", 0.6, 0.8),
            w("now", 0.8, 1.2),
        ];
        let spans = [span(0.0, 0.55, 1), span(0.55, 0.85, 2), span(0.85, 2.0, 1)];
        let out = split_turns(&[seg("we should go now", 0.0, 2.0)], &words, &spans);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].voice, 1);
    }

    #[test]
    fn segment_without_words_falls_back_to_max_overlap() {
        // Sage prints "Speaker 1" here only because it numbers inside the splitter; here
        // voices are numbered before splitting, so the longer overlap (11-15 s) is voice 2.
        let spans = [span(9.0, 11.0, 1), span(11.0, 16.0, 2)];
        let out = split_turns(&[seg("legacy", 10.0, 5.0)], &[], &spans);
        assert_eq!(out.iter().map(|t| t.voice).collect::<Vec<_>>(), [2]);
        assert_eq!(out[0].text, "legacy");
    }

    #[test]
    fn no_spans_leaves_the_text_untouched() {
        let s = seg("x", 0.0, 1.0);
        let out = split_turns(std::slice::from_ref(&s), &[w("x", 0.0, 0.5)], &[]);
        assert_eq!(
            out,
            vec![SpeakerTurn {
                start_ms: 0,
                end_ms: 1_000,
                voice: 0,
                text: "x".into()
            }]
        );
    }

    #[test]
    fn best_voice_uses_nearest_span_when_nothing_overlaps() {
        let spans = [span(0.0, 1.0, 1), span(5.0, 6.0, 2)];
        assert_eq!(best_voice(4_500, 4_800, &spans), Some(2));
        assert_eq!(best_voice(0, 1, &[]), None);
    }

    #[test]
    fn voices_are_numbered_by_first_appearance() {
        // Sage test_splitSession_reportsDiarizerIdToLabelMap: ids "b" then "a" -> 1, 2.
        let b = 7;
        let a = 3;
        let spans = renumber_by_first_appearance(&[(1_000, 3_000, a), (0, 1_000, b)]);
        assert_eq!(spans, vec![span(0.0, 1.0, 1), span(1.0, 3.0, 2)]);
        let words = [
            w("hello", 0.0, 0.9),
            w("there", 1.0, 1.9),
            w("friend", 2.0, 2.9),
        ];
        let out = split_turns(&[seg("hello there friend", 0.0, 3.0)], &words, &spans);
        assert_eq!(out.iter().map(|t| t.voice).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn join_turns_joins_under_one_and_a_half_seconds() {
        let t = |a: u64, b: u64, v: u32, s: &str| SpeakerTurn {
            start_ms: a,
            end_ms: b,
            voice: v,
            text: s.into(),
        };
        let joined = join_turns(vec![
            t(0, 1_000, 1, "Can you"),
            t(2_400, 3_000, 1, "take them?"),
            t(4_500, 5_000, 1, "Friday."),
            t(5_100, 6_000, 2, "Yes."),
        ]);
        assert_eq!(
            joined,
            vec![
                t(0, 3_000, 1, "Can you take them?"),
                t(4_500, 5_000, 1, "Friday."),
                t(5_100, 6_000, 2, "Yes."),
            ]
        );
    }

    // ---- Sage VoiceMatcherTests, ported (except the two applyMatches store tests).

    fn group(who: &str, e: &[&[f32]]) -> VoicePrintGroup {
        VoicePrintGroup {
            who_key: who.into(),
            embeddings: e.iter().map(|x| x.to_vec()).collect(),
        }
    }

    fn voices(v: &[(u32, &[f32])]) -> BTreeMap<u32, Vec<f32>> {
        v.iter().map(|(k, e)| (*k, e.to_vec())).collect()
    }

    #[test]
    fn cosine_basics() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!((cosine(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert!((cosine(&[2.0, 2.0], &[0.5, 0.5]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cosine_degenerate_inputs_score_zero() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0, 0.0]), 0.0);
        assert_eq!(cosine(&[], &[]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), 0.0);
    }

    #[test]
    fn mean_averages_and_skips_wrong_length() {
        assert_eq!(
            mean_embedding(&[vec![1.0, 0.0], vec![0.0, 1.0]]),
            Some(vec![0.5, 0.5])
        );
        assert_eq!(
            mean_embedding(&[vec![2.0, 4.0], vec![1.0, 2.0, 3.0], vec![4.0, 8.0]]),
            Some(vec![3.0, 6.0])
        );
        assert_eq!(mean_embedding(&[]), None);
        assert_eq!(mean_embedding(&[vec![]]), None);
    }

    #[test]
    fn centroids_group_by_voice() {
        let c = voice_centroids(&[
            (1, vec![1.0, 0.0]),
            (2, vec![0.0, 1.0]),
            (1, vec![0.0, 1.0]),
        ]);
        assert_eq!(c[&1], vec![0.5, 0.5]);
        assert_eq!(c[&2], vec![0.0, 1.0]);
    }

    #[test]
    fn match_accepts_above_threshold_only() {
        let m = match_voices(
            &voices(&[(1, &[0.95, 0.3, 0.0]), (2, &[0.5, 0.9, 0.0])]),
            &[group("handle:alex", &[&[1.0, 0.0, 0.0]])],
            MATCH_THRESHOLD,
        );
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].voice, 1);
        assert_eq!(m[0].who_key, "handle:alex");
        assert!(m[0].score >= MATCH_THRESHOLD);
    }

    #[test]
    fn threshold_is_pinned() {
        assert!((MATCH_THRESHOLD - 0.70).abs() < 1e-6);
    }

    #[test]
    fn group_uses_best_of_its_prints() {
        let m = match_voices(
            &voices(&[(1, &[0.0, 0.0, 1.0])]),
            &[group("handle:alex", &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]])],
            MATCH_THRESHOLD,
        );
        assert_eq!(
            m.iter().map(|x| x.who_key.as_str()).collect::<Vec<_>>(),
            ["handle:alex"]
        );
    }

    #[test]
    fn one_person_cannot_claim_two_voices() {
        let m = match_voices(
            &voices(&[(1, &[1.0, 0.1]), (2, &[1.0, 0.4])]),
            &[group("handle:alex", &[&[1.0, 0.0]])],
            MATCH_THRESHOLD,
        );
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].voice, 1);
    }

    #[test]
    fn one_voice_takes_its_best_person() {
        let m = match_voices(
            &voices(&[(1, &[1.0, 0.0])]),
            &[
                group("handle:alex", &[&[1.0, 0.4]]),
                group("handle:jordan", &[&[1.0, 0.05]]),
            ],
            MATCH_THRESHOLD,
        );
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].who_key, "handle:jordan");
    }

    #[test]
    fn two_people_two_voices() {
        let m = match_voices(
            &voices(&[(1, &[0.1, 1.0]), (2, &[1.0, 0.1])]),
            &[
                group("handle:alex", &[&[1.0, 0.0]]),
                group("me", &[&[0.0, 1.0]]),
            ],
            MATCH_THRESHOLD,
        );
        let by: BTreeMap<u32, &str> = m.iter().map(|x| (x.voice, x.who_key.as_str())).collect();
        assert_eq!(by, BTreeMap::from([(1, "me"), (2, "handle:alex")]));
    }

    #[test]
    fn no_prints_no_matches() {
        assert!(match_voices(&voices(&[(1, &[1.0, 0.0])]), &[], MATCH_THRESHOLD).is_empty());
    }

    #[test]
    fn sample_ranges_longest_first_capped_then_in_order() {
        let spans = [
            span(0.0, 5.0, 1),
            span(10.0, 40.0, 1),
            span(50.0, 90.0, 2),
            span(100.0, 120.0, 1),
            span(130.0, 130.0, 1),
        ];
        assert_eq!(
            sample_ranges(&spans, 1, 45_000),
            vec![(10_000, 40_000), (100_000, 120_000)]
        );
    }

    #[test]
    fn sample_ranges_unknown_voice_is_empty() {
        assert!(sample_ranges(&[span(0.0, 5.0, 1)], 7, 60_000).is_empty());
    }

    #[test]
    fn slice_concatenates_and_clips() {
        let samples: Vec<f32> = (0..100).map(|i| i as f32).collect();
        // Sage: ranges 1...2 and 9...20 s at 10 Hz.
        let out = slice_at(&samples, &[(1_000, 2_000), (9_000, 20_000)], 10);
        let mut want = samples[10..20].to_vec();
        want.extend_from_slice(&samples[90..100]);
        assert_eq!(out, want);
        // 16 kHz entry point.
        let s16: Vec<f32> = (0..32_000).map(|i| i as f32).collect();
        let want: Vec<f32> = (16_000..16_016).map(|i| i as f32).collect();
        assert_eq!(slice(&s16, &[(1_000, 1_001)]), want);
    }

    // ---- Clips and speech time.

    #[test]
    fn clips_are_long_turns_spaced_apart() {
        let t = |a: u64, b: u64, v: u32| SpeakerTurn {
            start_ms: a,
            end_ms: b,
            voice: v,
            text: "x".into(),
        };
        let turns = [
            t(0, 12_000, 1),
            t(5_000, 9_000, 1),
            t(40_000, 43_000, 1),
            t(80_000, 81_000, 1),
            t(90_000, 95_000, 2),
        ];
        assert_eq!(clips_for(&turns, 1), vec![(0, 8_000), (40_000, 43_000)]);
        // Only short turns: the longest, cut to 8 s.
        assert_eq!(
            clips_for(&[t(0, 1_500, 3), t(5_000, 5_500, 3)], 3),
            vec![(0, 1_500)]
        );
        assert!(clips_for(&turns, 9).is_empty());
    }

    #[test]
    fn alike_voices_merge_and_are_renumbered() {
        // Diarizer voices 1, 2, 3: 1 and 3 sound alike (cos ~0.99), 2 is someone else.
        let spans = [
            span(0.0, 2.0, 2),
            span(2.0, 6.0, 1),
            span(6.0, 7.0, 3),
            span(7.0, 9.0, 2),
        ];
        let centroids = BTreeMap::from([
            (1, vec![1.0, 0.1]),
            (2, vec![0.0, 1.0]),
            (3, vec![1.0, 0.0]),
        ]);
        let (out, voices) = merge_voices(&spans, &centroids, 0.5);
        assert_eq!(
            out.iter().map(|s| s.voice).collect::<Vec<_>>(),
            [1, 2, 2, 1],
            "first to speak is voice 1"
        );
        assert_eq!(voices.len(), 2);
        assert_eq!((voices[1].0, voices[1].1), (2, 5_000));
        // Speech-time-weighted: 4 s of [1, 0.1] and 1 s of [1, 0].
        assert!((voices[1].2[1] - 0.08).abs() < 1e-6, "{:?}", voices[1].2);
        // Nothing alike enough: nothing merges.
        let (out, voices) = merge_voices(&spans, &centroids, 0.9999);
        assert_eq!(voices.len(), 3);
        assert_eq!(out[0].voice, 1);
    }

    #[test]
    fn speech_time_counts_overlaps_once() {
        let spans = [
            span(0.0, 2.0, 1),
            span(1.0, 3.0, 1),
            span(5.0, 6.0, 1),
            span(0.0, 9.0, 2),
        ];
        assert_eq!(speech_ms(&spans, 1), 4_000);
    }
}
