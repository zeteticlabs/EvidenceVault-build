//! Speed check for the overnight estimate (used by the Windows CI benchmark job).
//!
//! `transcribe_bench <model_dir> <audio_file>` loads the pinned Parakeet model from
//! `model_dir`, decodes and transcribes `audio_file` once, and prints one JSON line:
//! `{"load_ms":..,"decode_ms":..,"transcribe_ms":..,"audio_ms":..,"rtf":..,"threads":..,
//! "engine":"..","text":".."}`. `rtf` (real-time factor) is decode + transcribe time divided by
//! the audio's length: 0.25 means a 60 s voice note takes 15 s.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use transcribe::{PARAKEET_V3_INT8, Transcriber, decode_file, engine_name};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model_dir, audio] = args.as_slice() else {
        eprintln!("usage: transcribe_bench <model_dir> <audio_file>");
        return ExitCode::from(2);
    };
    let never = AtomicBool::new(false);

    let t = Instant::now();
    let transcriber = match Transcriber::load(&PARAKEET_V3_INT8, &PathBuf::from(model_dir)) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("load failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let load_ms = t.elapsed().as_millis();

    let t = Instant::now();
    let decoded = match decode_file(&PathBuf::from(audio), &never) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("decode failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let decode_ms = t.elapsed().as_millis();

    let t = Instant::now();
    let transcript = match transcriber.transcribe_audio(&decoded, &never) {
        Ok(tr) => tr,
        Err(e) => {
            eprintln!("transcribe failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let transcribe_ms = t.elapsed().as_millis();

    let audio_ms = decoded.duration_ms();
    let rtf = (decode_ms + transcribe_ms) as f64 / audio_ms.max(1) as f64;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    let line = serde_json::json!({
        "load_ms": load_ms,
        "decode_ms": decode_ms,
        "transcribe_ms": transcribe_ms,
        "audio_ms": audio_ms,
        "rtf": rtf,
        "threads": threads,
        "engine": engine_name(),
        "text": transcript.text,
    });
    println!("{line}");
    ExitCode::SUCCESS
}
