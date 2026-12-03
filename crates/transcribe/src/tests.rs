//! Decoding tests on tiny fictional clips (macOS `say`, then afconvert / ffmpeg / lame), and
//! real-model tests that run only with `PARAKEET_MODEL_DIR` set (`cargo test -- --ignored`).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crate::*;

const EN: &str =
    "Please pick up the children from school on Friday afternoon and bring their soccer shoes.";
const ES: &str = "Por favor, recoge a los niños de la escuela el viernes por la tarde.";
const SHORT: &str = "Call me back tonight.";

/// (fixture, spoken text, length in seconds).
const CLIPS: &[(&str, &str, f32)] = &[
    ("en.opus", EN, 4.57),       // WhatsApp-style Opus in Ogg, 16 kbit/s mono
    ("en.caf", EN, 4.57),        // iMessage-style Opus in CAF
    ("en.m4a", EN, 4.57),        // Voice Memos-style AAC in MP4
    ("en.aac", EN, 4.57),        // raw ADTS AAC
    ("en.mp3", EN, 4.57),        // MP3
    ("es.opus", ES, 4.34),       // Spanish, Opus in Ogg
    ("es-stereo.ogg", ES, 4.34), // stereo Opus
    ("short-pcm.caf", SHORT, 1.33),
    ("short.wav", SHORT, 1.33),
    ("short.flac", SHORT, 1.33),
    ("short.aiff", SHORT, 1.33),
    ("short-vorbis.ogg", SHORT, 1.33),
    ("short-alac.m4a", SHORT, 1.33), // Voice Memos "Lossless"
    // Layered Voice Memos: SHORT on track 1, silence then a 1 kHz tone (to 2.0 s) on track 2.
    ("layers.qta", SHORT, 2.0),
];

#[test]
fn every_sound_layer_is_mixed_in() {
    let a = decode_file(&fixture("layers.qta"), &never()).expect("decode");
    let secs = a.samples.len() as f32 / SAMPLE_RATE as f32;
    assert!(
        (secs - 2.0).abs() < 0.15,
        "as long as the longer track (AAC padding aside): {secs:.2} s"
    );
    let at = |s: f32| (s * SAMPLE_RATE as f32) as usize;
    // Only the voice (track 1) sounds before 0.8 s; only the tone (track 2) after 1.4 s.
    let voice = rms(&a.samples[at(0.1)..at(0.75)]);
    let tone = rms(&a.samples[at(1.45)..at(1.95)]);
    assert!(voice > 0.005, "track 1 missing ({voice})");
    assert!(tone > 0.1, "track 2 missing ({tone})");
    let one = decode_file(&fixture("short.wav"), &never()).expect("decode");
    assert!(
        rms(&one.samples[at(0.1)..at(0.75)]) > voice,
        "mixed at 1/tracks"
    );
}

#[test]
fn too_many_sound_layers_say_so() {
    match decode_file(&fixture("five-layers.qta"), &never()) {
        Err(TranscribeError::Unsupported(m)) => assert_eq!(
            m,
            "This recording has more sound layers than this app can mix (5)."
        ),
        other => panic!("expected unsupported, got {other:?}"),
    }
}

/// A playback window is exactly the matching stretch of the whole decode (section 6.2).
#[test]
fn a_window_is_the_same_samples_as_the_whole() {
    let path = fixture("en.mp3");
    let whole = decode_bytes(std::fs::read(&path).expect("read"), Some("mp3"), &never())
        .expect("decode")
        .samples;
    for window_ms in [300_000u64, 1_000, 700] {
        let window = 3_000 / window_ms;
        let file = std::fs::File::open(&path).expect("open");
        let part = decode_window(
            Box::new(file),
            Some("mp3"),
            window * window_ms,
            window_ms,
            &never(),
        )
        .expect("window");
        let start = (window * window_ms * 16) as usize;
        let end = (start + (window_ms * 16) as usize).min(whole.len());
        assert_eq!(part.samples, whole[start..end], "window_ms {window_ms}");
        let three = 3_000 * 16 - start;
        assert_eq!(part.samples[three], whole[3_000 * 16]);
    }
    let file = std::fs::File::open(&path).expect("open");
    let past = decode_window(Box::new(file), Some("mp3"), 60_000, 1_000, &never()).expect("past");
    assert!(past.samples.is_empty());
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(name)
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

#[test]
fn every_fixture_decodes_to_16k_mono_of_the_right_length() {
    for (name, _, secs) in CLIPS {
        let audio = decode_file(&fixture(name), &never()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let got = audio.samples.len() as f32 / SAMPLE_RATE as f32;
        assert!(
            (got - secs).abs() < 0.12 * secs + 0.1,
            "{name}: {got:.2} s, expected about {secs} s"
        );
        let level = rms(&audio.samples);
        assert!(level > 0.01, "{name}: too quiet ({level})");
        assert!(audio.samples.iter().all(|x| (-1.0..=1.0).contains(x)));
    }
}

#[test]
fn bytes_decode_like_files_with_or_without_a_hint() {
    let path = fixture("en.opus");
    let data = std::fs::read(&path).expect("read");
    let from_file = decode_file(&path, &never()).expect("file");
    let hinted = decode_bytes(data.clone(), Some("OPUS"), &never()).expect("hinted");
    let sniffed = decode_bytes(data, None, &never()).expect("sniffed");
    assert_eq!(from_file, hinted);
    assert_eq!(from_file, sniffed);
    assert_eq!(from_file.duration_ms() / 100, 45);
}

#[test]
fn bad_input_is_a_clear_error_not_a_panic() {
    let cases: Vec<(Vec<u8>, Option<&str>)> = vec![
        (b"This is a text file, not audio.".to_vec(), Some("opus")),
        (
            (0..5000u32).map(|i| (i * 7919 % 251) as u8).collect(),
            Some("caf"),
        ),
        ((0..5000u32).map(|i| (i * 31 % 256) as u8).collect(), None),
        (b"OggS\x00\x02garbage".to_vec(), Some("ogg")),
        (b"caff\x00\x01\x00\x00".to_vec(), Some("caf")),
    ];
    for (data, ext) in cases {
        let r = decode_bytes(data, ext, &never());
        assert!(
            matches!(
                r,
                Err(TranscribeError::Unsupported(_)) | Err(TranscribeError::Decode(_))
            ),
            "{ext:?}: {r:?}"
        );
    }
    assert!(matches!(
        decode_bytes(Vec::new(), Some("wav"), &never()),
        Err(TranscribeError::Decode(_))
    ));
    assert!(matches!(
        decode_file(Path::new("/no/such/voice-note.opus"), &never()),
        Err(TranscribeError::Io(_))
    ));
    // Cut-off files: an error or the part that is there, never a panic.
    for name in ["en.opus", "en.caf", "en.m4a", "en.mp3", "short.wav"] {
        let data = std::fs::read(fixture(name)).expect("read");
        for cut in [10, 100, data.len() / 2] {
            let ext = name.rsplit('.').next();
            let _ = decode_bytes(data[..cut].to_vec(), ext, &never());
        }
    }
}

#[test]
fn decoding_can_be_cancelled() {
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        decode_file(&fixture("en.m4a"), &cancel),
        Err(TranscribeError::Cancelled)
    ));
}

#[test]
fn the_source_file_is_not_changed() {
    let path = fixture("en.caf");
    let before = std::fs::read(&path).expect("read");
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    decode_file(&path, &never()).expect("decode");
    assert_eq!(std::fs::read(&path).expect("read"), before);
    assert_eq!(
        std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
        modified
    );
}

// ---------------------------------------------------------------------- word error rate

/// Lowercase words without punctuation.
fn words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric() || *c == '\'')
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Word error rate: word-level edit distance / reference length.
pub(crate) fn wer(reference: &str, hypothesis: &str) -> f32 {
    let (r, h) = (words(reference), words(hypothesis));
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    for (i, rw) in r.iter().enumerate() {
        let mut cur = vec![i + 1; h.len() + 1];
        for (j, hw) in h.iter().enumerate() {
            let sub = prev[j] + usize::from(rw != hw);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[h.len()] as f32 / r.len().max(1) as f32
}

#[test]
fn wer_counts_word_edits() {
    assert_eq!(wer("a b c d", "a b c d"), 0.0);
    assert_eq!(wer("Hello, there.", "hello there"), 0.0);
    assert_eq!(wer("a b c d", "a x c"), 0.5);
}

// ---------------------------------------------------------------------- real model

/// The model folder from `PARAKEET_MODEL_DIR`.
fn model() -> Arc<Transcriber> {
    let dir = std::env::var_os("PARAKEET_MODEL_DIR")
        .expect("set PARAKEET_MODEL_DIR to the folder with the Parakeet v3 int8 files");
    Arc::new(Transcriber::load(&PARAKEET_V3_INT8, Path::new(&dir)).expect("load model"))
}

#[test]
#[ignore = "needs the Parakeet model: PARAKEET_MODEL_DIR=... cargo test -p transcribe -- --ignored"]
fn real_model_transcribes_every_format() {
    let t = model();
    let (mut audio_secs, mut busy_secs) = (0.0f64, 0.0f64);
    for (name, reference, _) in CLIPS {
        let started = Instant::now();
        let tr = t
            .transcribe(&AudioInput::Path(fixture(name)), &never())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        busy_secs += started.elapsed().as_secs_f64();
        audio_secs += tr.duration_ms as f64 / 1000.0;
        let w = wer(reference, &tr.text);
        println!("{name:>14}: WER {w:.2}  {:?}", tr.text);
        assert!(w <= 0.2, "{name}: WER {w} for {:?}", tr.text);
        assert_eq!(tr.model_id, "parakeet-v3-int8");
        assert!(!tr.incomplete, "{name}");
        assert!(tr.engine.starts_with("sherpa-onnx "), "{}", tr.engine);
        assert!(!tr.segments.is_empty());
        let last = tr.segments.last().map(|s| s.end_ms).unwrap_or(0);
        assert!(last <= tr.duration_ms + 600, "{name}: {:?}", tr.segments);
        assert!(
            tr.segments
                .windows(2)
                .all(|w| w[0].start_ms <= w[1].start_ms)
        );
    }
    println!(
        "speed: {audio_secs:.1} s of audio in {busy_secs:.1} s = {:.1}x real time",
        audio_secs / busy_secs
    );
}

#[test]
#[ignore = "needs the Parakeet model"]
fn real_model_handles_long_audio_in_pieces() {
    let t = model();
    let clip = decode_file(&fixture("en.m4a"), &never()).expect("decode");
    // About 75 s: the clip 13 times with 1.2 s of silence between.
    let mut long = Audio::default();
    for _ in 0..13 {
        long.samples.extend_from_slice(&clip.samples);
        long.samples
            .extend(std::iter::repeat_n(0.0, SAMPLE_RATE as usize * 6 / 5));
    }
    let started = Instant::now();
    let tr = t.transcribe_audio(&long, &never()).expect("transcribe");
    let busy = started.elapsed().as_secs_f64();
    let reference = vec![EN; 13].join(" ");
    let w = wer(&reference, &tr.text);
    println!(
        "long: {:.1} s of audio in {busy:.1} s, WER {w:.3}, {} segments",
        tr.duration_ms as f64 / 1000.0,
        tr.segments.len()
    );
    assert!(w <= 0.1, "WER {w}: {}", tr.text);
    assert!(tr.segments.len() >= 10);
    let last = tr.segments.last().map(|s| s.end_ms).unwrap_or(0);
    assert!(last > 60_000 && last <= tr.duration_ms + 600, "{last}");
}

#[test]
#[ignore = "needs the Parakeet model"]
fn real_model_runs_on_a_worker_thread_and_cancels() {
    let t = model();
    let data = std::fs::read(fixture("es.opus")).expect("read");
    let task = TranscribeTask::spawn(
        Arc::clone(&t),
        AudioInput::Bytes {
            data: data.clone(),
            extension: Some("opus".into()),
        },
    )
    .expect("spawn");
    let tr = task.wait().expect("transcript");
    assert!(wer(ES, &tr.text) <= 0.2, "{}", tr.text);

    let task = TranscribeTask::spawn(
        t,
        AudioInput::Bytes {
            data,
            extension: Some("opus".into()),
        },
    )
    .expect("spawn");
    task.cancel();
    assert!(matches!(task.wait(), Err(TranscribeError::Cancelled)));
}

#[test]
fn damage_in_the_middle_marks_the_audio_incomplete() {
    for (name, _, _) in CLIPS {
        let a = decode_file(&fixture(name), &never()).expect("decode");
        assert!(
            !a.is_incomplete(),
            "{name}: clean file marked incomplete: {a:?}"
        );
    }
    // A damaged stretch in the middle: either an error, or audio that says it is partial.
    for name in [
        "en.opus",
        "es-stereo.ogg",
        "en.caf",
        "en.m4a",
        "en.mp3",
        "en.aac",
    ] {
        let mut data = std::fs::read(fixture(name)).expect("read");
        let mid = data.len() / 2;
        let end = (mid + 2000).min(data.len());
        data[mid..end].fill(0xff);
        match decode_bytes(data, name.rsplit('.').next(), &never()) {
            Ok(a) => assert!(a.is_incomplete(), "{name}: damage not noticed"),
            Err(e) => assert!(matches!(e, TranscribeError::Decode(_)), "{name}: {e}"),
        }
    }
    let short = Audio {
        samples: vec![0.0; SAMPLE_RATE as usize * 3],
        declared_ms: Some(5_000),
        ..Audio::default()
    };
    assert!(short.is_incomplete());
    let padded = Audio {
        samples: vec![0.0; SAMPLE_RATE as usize * 3],
        declared_ms: Some(3_100),
        ..Audio::default()
    };
    assert!(!padded.is_incomplete());
}

#[test]
fn codecs_are_probed_for_playback() {
    let probe = |name: &str| {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string());
        probe_codec(std::fs::read(fixture(name)).expect("read"), ext.as_deref())
    };
    assert_eq!(probe("en.m4a"), Some(AudioCodec::Aac));
    assert_eq!(probe("short-alac.m4a"), Some(AudioCodec::Alac));
    assert_eq!(probe("en.mp3"), Some(AudioCodec::Mp3));
    assert_eq!(probe("en.opus"), Some(AudioCodec::Opus));
    assert_eq!(probe("short-vorbis.ogg"), Some(AudioCodec::Vorbis));
    assert_eq!(probe("short.flac"), Some(AudioCodec::Flac));
    assert_eq!(probe("short.wav"), Some(AudioCodec::Pcm));
    assert_eq!(probe_codec(b"not audio at all".to_vec(), Some("m4a")), None);
}

#[test]
fn a_window_read_from_a_plain_reader_matches_the_whole_decode() {
    let bytes = std::fs::read(fixture("en.mp3")).expect("read");
    let whole = decode_bytes(bytes.clone(), Some("mp3"), &never()).expect("decode");
    let rate = SAMPLE_RATE as usize;
    // Window 1 of 2 s windows holds 3.0 s.
    let w = decode_window_reader(Cursor::new(bytes), Some("mp3"), 2_000, 2_000, &never())
        .expect("window");
    assert_eq!(w.samples.len(), 2 * rate);
    assert_eq!(w.samples[rate], whole.samples[3 * rate]);
}

#[test]
fn samples_round_trip_through_a_wav() {
    let one = decode_file(&fixture("short.wav"), &never()).expect("decode");
    let again = decode_bytes(wav_bytes(&one.samples), Some("wav"), &never()).expect("decode");
    assert_eq!(again.samples.len(), one.samples.len());
    let worst = one
        .samples
        .iter()
        .zip(&again.samples)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 1e-3, "16-bit rounding only ({worst})");
}
