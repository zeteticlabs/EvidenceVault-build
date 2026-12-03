//! Speech to text with sherpa-onnx, in this process, on a worker thread.
//!
//! Long audio is cut into pieces of at most 30 seconds, each cut placed at the quietest moment
//! between 20 and 30 seconds so a word is not split; each piece is recognised on its own and
//! the timings are shifted back onto the whole recording. Segments follow sentence ends.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use chrono::Utc;
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use vault_core::{Transcript, TranscriptSegment};

use crate::audio::{self, Audio, AudioInput, SAMPLE_RATE};
use crate::catalog::ModelSpec;
use crate::speakers::Word;
use crate::{Result, TranscribeError};

const RATE: usize = SAMPLE_RATE as usize;
/// Longest piece given to the model at once.
const CHUNK_MAX: usize = 30 * RATE;
/// Earliest point of a piece where it may be cut.
const CHUNK_MIN: usize = 20 * RATE;
/// Frame used to find the quietest moment (100 ms).
const FRAME: usize = RATE / 10;
/// Silence added after each piece so its last word is finished (0.5 s).
const TAIL: usize = RATE / 2;

/// `"sherpa-onnx <version>"` of the linked library.
pub fn engine_name() -> String {
    format!("sherpa-onnx {}", sherpa_onnx::version())
}

/// A loaded model, ready to transcribe. Loading takes a few seconds and about 1 GB of memory;
/// keep one and share it (it is `Send + Sync`).
pub struct Transcriber {
    recognizer: OfflineRecognizer,
    spec: &'static ModelSpec,
    engine: String,
}

impl std::fmt::Debug for Transcriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transcriber")
            .field("model", &self.spec.id)
            .field("engine", &self.engine)
            .finish()
    }
}

impl Transcriber {
    /// Loads the model whose files are in `model_dir` (see [`crate::download_model`]). Every
    /// file must be present with its catalog size.
    pub fn load(spec: &'static ModelSpec, model_dir: &Path) -> Result<Transcriber> {
        for f in spec.files() {
            let ok = fs::metadata(model_dir.join(f.file_name)).is_ok_and(|m| m.len() == f.size);
            if !ok {
                return Err(TranscribeError::ModelMissing);
            }
        }
        let path = |name: &str| Some(model_dir.join(name).to_string_lossy().into_owned());
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: path(spec.encoder.file_name),
            decoder: path(spec.decoder.file_name),
            joiner: path(spec.joiner.file_name),
        };
        config.model_config.tokens = path(spec.tokens.file_name);
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.provider = Some("cpu".into());
        config.model_config.num_threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(2) as i32;
        config.decoding_method = Some("greedy_search".into());
        let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
            TranscribeError::ModelLoad("the speech model could not be loaded".into())
        })?;
        Ok(Transcriber {
            recognizer,
            spec,
            engine: engine_name(),
        })
    }

    /// The model this transcriber runs.
    pub fn model(&self) -> &'static ModelSpec {
        self.spec
    }

    /// Decodes and transcribes `input`. `cancel` is checked between packets and pieces.
    pub fn transcribe(&self, input: &AudioInput, cancel: &AtomicBool) -> Result<Transcript> {
        let audio = audio::decode(input, cancel)?;
        self.transcribe_audio(&audio, cancel)
    }

    /// Transcribes audio already decoded to 16 kHz mono.
    pub fn transcribe_audio(&self, audio: &Audio, cancel: &AtomicBool) -> Result<Transcript> {
        self.run(audio, cancel, None)
    }

    /// The same work as [`Transcriber::transcribe_audio`] (an identical [`Transcript`]) plus
    /// every word with its time, from the model's token timestamps. A piece without usable
    /// timestamps gives no words (the speaker split then falls back to whole segments).
    pub fn transcribe_words(
        &self,
        audio: &Audio,
        cancel: &AtomicBool,
    ) -> Result<(Transcript, Vec<Word>)> {
        let mut words = Vec::new();
        let t = self.run(audio, cancel, Some(&mut words))?;
        Ok((t, words))
    }

    fn run(
        &self,
        audio: &Audio,
        cancel: &AtomicBool,
        mut words: Option<&mut Vec<Word>>,
    ) -> Result<Transcript> {
        let mut texts = Vec::new();
        let mut segments = Vec::new();
        let mut language = None;
        for (start, end) in chunk_bounds(&audio.samples) {
            if cancel.load(Ordering::SeqCst) {
                return Err(TranscribeError::Cancelled);
            }
            let mut piece = Vec::with_capacity(end - start + TAIL);
            piece.extend_from_slice(&audio.samples[start..end]);
            piece.resize(end - start + TAIL, 0.0);
            let stream = self.recognizer.create_stream();
            stream.accept_waveform(SAMPLE_RATE as i32, &piece);
            self.recognizer.decode(&stream);
            let Some(r) = stream.get_result() else {
                continue;
            };
            let text = clean(&r.text);
            if text.is_empty() {
                continue;
            }
            if language.is_none() && !r.lang.trim().is_empty() {
                language = Some(r.lang.trim().to_string());
            }
            let offset_ms = (start * 1000 / RATE) as u64;
            let piece_end_ms = (end * 1000 / RATE) as u64;
            let timestamps = r.timestamps.unwrap_or_default();
            if let Some(w) = words.as_deref_mut() {
                w.extend(words_of(
                    &r.tokens,
                    &timestamps,
                    r.durations.as_deref(),
                    offset_ms,
                    piece_end_ms,
                ));
            }
            segments.extend(sentences(
                &r.tokens,
                &timestamps,
                r.durations.as_deref(),
                offset_ms,
                piece_end_ms,
                &text,
            ));
            texts.push(text);
        }
        Ok(Transcript {
            text: texts.join(" "),
            language,
            segments,
            engine: self.engine.clone(),
            model_id: self.spec.id.to_string(),
            duration_ms: audio.duration_ms(),
            created_utc: Utc::now(),
            incomplete: audio.is_incomplete(),
        })
    }
}

/// A transcription running on its own thread.
pub struct TranscribeTask {
    handle: JoinHandle<Result<Transcript>>,
    cancel: Arc<AtomicBool>,
}

impl TranscribeTask {
    /// Starts transcribing `input` on a new thread.
    pub fn spawn(transcriber: Arc<Transcriber>, input: AudioInput) -> Result<TranscribeTask> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let handle = std::thread::Builder::new()
            .name("transcribe".into())
            .spawn(move || transcriber.transcribe(&input, &flag))?;
        Ok(TranscribeTask { handle, cancel })
    }

    /// Asks the task to stop; [`TranscribeTask::wait`] then returns `Cancelled` soon.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// True once the thread has finished.
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    /// Waits for the result.
    pub fn wait(self) -> Result<Transcript> {
        self.handle
            .join()
            .unwrap_or_else(|_| Err(TranscribeError::ModelLoad("transcription stopped".into())))
    }
}

/// `[start, end)` sample ranges of the pieces: at most 30 s each, cut at the quietest 100 ms
/// between 20 and 30 s.
pub(crate) fn chunk_bounds(samples: &[f32]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < samples.len() {
        let left = samples.len() - start;
        if left <= CHUNK_MAX {
            out.push((start, samples.len()));
            break;
        }
        let window = &samples[start + CHUNK_MIN..start + CHUNK_MAX];
        let quietest = window
            .as_chunks::<FRAME>()
            .0
            .iter()
            .enumerate()
            .map(|(i, f)| (i, f.iter().map(|s| s * s).sum::<f32>()))
            .fold(
                (0, f32::INFINITY),
                |best, (i, e)| {
                    if e < best.1 { (i, e) } else { best }
                },
            )
            .0;
        let cut = start + CHUNK_MIN + quietest * FRAME + FRAME / 2;
        out.push((start, cut));
        start = cut;
    }
    out
}

/// Collapses runs of white space.
fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words of one piece from its tokens: a token that starts with `▁` (U+2581) or a space starts
/// a new word, others join the current one. A word ends at its last token's
/// `timestamp + duration`, else the next token's timestamp, else +200 ms; times are offset by
/// the piece start and clamped to its end. No usable timings: no words.
pub(crate) fn words_of(
    tokens: &[String],
    timestamps: &[f32],
    durations: Option<&[f32]>,
    offset_ms: u64,
    piece_end_ms: u64,
) -> Vec<Word> {
    if tokens.is_empty() || tokens.len() != timestamps.len() {
        return Vec::new();
    }
    let ms = |secs: f32| (offset_ms + (secs.max(0.0) * 1000.0).round() as u64).min(piece_end_ms);
    let end_of = |i: usize| -> f32 {
        match durations.and_then(|d| d.get(i)) {
            Some(d) if *d > 0.0 => timestamps[i] + d,
            _ => timestamps
                .get(i + 1)
                .copied()
                .unwrap_or(timestamps[i] + 0.2),
        }
    };
    let mut out: Vec<Word> = Vec::new();
    let mut current: Option<(usize, usize, String)> = None;
    let flush = |cur: Option<(usize, usize, String)>, out: &mut Vec<Word>| {
        if let Some((first, last, text)) = cur {
            let text = text.trim().to_string();
            if !text.is_empty() {
                let start = ms(timestamps[first]);
                out.push(Word {
                    start_ms: start,
                    end_ms: ms(end_of(last)).max(start),
                    text,
                });
            }
        }
    };
    for (i, tok) in tokens.iter().enumerate() {
        let starts_word = tok.starts_with('\u{2581}') || tok.starts_with(' ');
        let piece = tok.replace('\u{2581}', " ");
        match current.as_mut() {
            Some((_, last, text)) if !starts_word => {
                *last = i;
                text.push_str(&piece);
            }
            _ => {
                flush(current.take(), &mut out);
                current = Some((i, i, piece));
            }
        }
    }
    flush(current.take(), &mut out);
    // A token may carry spaces inside it: keep one word per white-space separated piece so
    // the words joined by single spaces equal the cleaned text.
    out.into_iter()
        .flat_map(|w| {
            let parts: Vec<&str> = w.text.split_whitespace().collect();
            if parts.len() <= 1 {
                vec![w]
            } else {
                parts
                    .into_iter()
                    .map(|p| Word {
                        start_ms: w.start_ms,
                        end_ms: w.end_ms,
                        text: p.to_string(),
                    })
                    .collect()
            }
        })
        .collect()
}

/// Splits one piece into sentence segments using the token timings. Falls back to one segment
/// for the whole piece when the engine gave no usable timings.
fn sentences(
    tokens: &[String],
    timestamps: &[f32],
    durations: Option<&[f32]>,
    offset_ms: u64,
    piece_end_ms: u64,
    whole_text: &str,
) -> Vec<TranscriptSegment> {
    let ms = |secs: f32| offset_ms + (secs.max(0.0) * 1000.0).round() as u64;
    if tokens.is_empty() || tokens.len() != timestamps.len() {
        return vec![TranscriptSegment {
            start_ms: offset_ms,
            end_ms: piece_end_ms,
            text: whole_text.to_string(),
        }];
    }
    let mut out = Vec::new();
    let mut text = String::new();
    let mut first: Option<usize> = None;
    for (i, tok) in tokens.iter().enumerate() {
        first.get_or_insert(i);
        text.push_str(&tok.replace('\u{2581}', " "));
        let ends_sentence = tok.trim_end().ends_with(['.', '?', '!', '…']);
        if ends_sentence || i + 1 == tokens.len() {
            let t = clean(&text);
            if let (false, Some(f)) = (t.is_empty(), first) {
                let end_secs = match durations.and_then(|d| d.get(i)) {
                    Some(d) if *d > 0.0 => timestamps[i] + d,
                    _ => timestamps
                        .get(i + 1)
                        .copied()
                        .unwrap_or(timestamps[i] + 0.2),
                };
                out.push(TranscriptSegment {
                    start_ms: ms(timestamps[f]),
                    end_ms: ms(end_secs).min(piece_end_ms).max(ms(timestamps[f])),
                    text: t,
                });
            }
            text.clear();
            first = None;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_one_piece() {
        let s = vec![0.1f32; 5 * RATE];
        assert_eq!(chunk_bounds(&s), vec![(0, 5 * RATE)]);
        assert!(chunk_bounds(&[]).is_empty());
    }

    #[test]
    fn long_audio_is_cut_at_the_quiet_moment() {
        // 70 s of "speech" with silence at 25.0-25.3 s and at 52.0-52.3 s.
        let mut s = vec![0.3f32; 70 * RATE];
        for q in [25 * RATE, 52 * RATE] {
            s[q..q + 3 * FRAME].iter_mut().for_each(|x| *x = 0.0);
        }
        let b = chunk_bounds(&s);
        assert_eq!(b.len(), 3, "{b:?}");
        assert!(
            (25 * RATE..25 * RATE + 3 * FRAME).contains(&b[0].1),
            "{b:?}"
        );
        assert!(
            (52 * RATE..52 * RATE + 3 * FRAME).contains(&b[1].1),
            "{b:?}"
        );
        assert_eq!(b[2].1, s.len());
        for w in b.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
        assert!(b.iter().all(|(a, z)| z - a <= CHUNK_MAX));
    }

    #[test]
    fn sentences_follow_punctuation_and_timings() {
        let tokens: Vec<String> = ["\u{2581}Hi", ".", "\u{2581}See", "\u{2581}you", "."]
            .map(String::from)
            .to_vec();
        let ts = [0.1, 0.4, 1.0, 1.3, 1.6];
        let seg = sentences(&tokens, &ts, None, 30_000, 32_000, "Hi. See you.");
        assert_eq!(
            seg,
            vec![
                TranscriptSegment {
                    start_ms: 30_100,
                    end_ms: 31_000,
                    text: "Hi.".into()
                },
                TranscriptSegment {
                    start_ms: 31_000,
                    end_ms: 31_800,
                    text: "See you.".into()
                },
            ]
        );
        // No timings: one segment for the piece.
        let seg = sentences(&tokens, &[], None, 0, 2_000, "Hi. See you.");
        assert_eq!(seg.len(), 1);
        assert_eq!(seg[0].end_ms, 2_000);
    }

    #[test]
    fn words_follow_token_boundaries() {
        let tokens: Vec<String> = ["\u{2581}Hi", ".", "\u{2581}See", "\u{2581}yo", "u", "."]
            .map(String::from)
            .to_vec();
        let ts = [0.1, 0.4, 1.0, 1.3, 1.5, 1.6];
        let durs = [0.2, 0.1, 0.2, 0.2, 0.1, 0.1];
        let w = words_of(&tokens, &ts, Some(&durs), 30_000, 31_650);
        assert_eq!(
            w,
            vec![
                Word {
                    start_ms: 30_100,
                    end_ms: 30_500,
                    text: "Hi.".into()
                },
                Word {
                    start_ms: 31_000,
                    end_ms: 31_200,
                    text: "See".into()
                },
                // Clamped to the piece end.
                Word {
                    start_ms: 31_300,
                    end_ms: 31_650,
                    text: "you.".into()
                },
            ]
        );
        let joined = w
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, clean("Hi. See you."));
        // Without durations: the next token's time, else +200 ms.
        let w = words_of(&tokens, &ts, None, 0, 10_000);
        assert_eq!((w[0].start_ms, w[0].end_ms), (100, 1_000));
        assert_eq!(w[2].end_ms, 1_800);
        // No usable timings: no words.
        assert!(words_of(&tokens, &ts[..2], None, 0, 1_000).is_empty());
    }
}
