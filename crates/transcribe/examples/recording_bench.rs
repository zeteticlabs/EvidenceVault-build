//! Two-voice check and speed for recorded conversations (Windows CI only, docs/RECORDINGS.md
//! section 9). Never run it on the development Mac.
//!
//! `recording_bench <models_root> <audio_file>` loads Parakeet from
//! `<models_root>/parakeet-v3-int8/` and the speaker files from `<models_root>/speakers-v1/`
//! (4 threads), then runs exactly the app's pipeline: `transcribe_words`, `Diarizer::diarize`,
//! `split_turns`, `join_turns`. It prints one JSON line:
//! `{"audio_s":..,"transcribe_s":..,"separate_s":..,"voices":..,"turns":[{voice,start_ms,end_ms,text}]}`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use transcribe::speakers::{join_turns, split_turns};
use transcribe::{Diarizer, PARAKEET_V3_INT8, Transcriber, decode_file, model_dir};

fn fail(what: &str, e: impl std::fmt::Display) -> ExitCode {
    eprintln!("{what} failed: {e}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, audio] = args.as_slice() else {
        eprintln!("usage: recording_bench <models_root> <audio_file>");
        return ExitCode::from(2);
    };
    let root = PathBuf::from(root);
    let never = AtomicBool::new(false);

    let transcriber =
        match Transcriber::load(&PARAKEET_V3_INT8, &model_dir(&root, &PARAKEET_V3_INT8)) {
            Ok(t) => t,
            Err(e) => return fail("speech model load", e),
        };
    let diarizer = match Diarizer::load(&root, 4) {
        Ok(d) => d,
        Err(e) => return fail("speaker files load", e),
    };
    let decoded = match decode_file(&PathBuf::from(audio), &never) {
        Ok(a) => a,
        Err(e) => return fail("decode", e),
    };

    let t = Instant::now();
    let (transcript, words) = match transcriber.transcribe_words(&decoded, &never) {
        Ok(x) => x,
        Err(e) => return fail("transcribe", e),
    };
    let transcribe_s = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let separation = match diarizer.diarize(&decoded, &never) {
        Ok(d) => d,
        Err(e) => return fail("separate", e),
    };
    let separate_s = t.elapsed().as_secs_f64();

    let turns = join_turns(split_turns(&transcript.segments, &words, &separation.spans));
    let line = serde_json::json!({
        "audio_s": decoded.duration_ms() as f64 / 1000.0,
        "transcribe_s": transcribe_s,
        "separate_s": separate_s,
        "voices": separation.voices.len(),
        "turns": turns
            .iter()
            .map(|t| serde_json::json!({
                "voice": t.voice,
                "start_ms": t.start_ms,
                "end_ms": t.end_ms,
                "text": t.text,
            }))
            .collect::<Vec<_>>(),
    });
    println!("{line}");
    ExitCode::SUCCESS
}
