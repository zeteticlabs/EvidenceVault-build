//! Load a real model through the worker process and answer one short question.
//!
//! `cargo run --release -p local-llm --example smoke -- <model.gguf> [max_tokens] [filler_messages] [stop_after_ms]`
//!
//! The example spawns itself with `--assistant-worker`, exactly like the desktop app does.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use local_llm::{GenerateRequest, WORKER_FLAG, WorkerHandle, run_worker};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(WORKER_FLAG) {
        let Some(model) = args.get(2) else {
            eprintln!("missing model path");
            std::process::exit(2);
        };
        run_worker(&PathBuf::from(model));
    }
    let Some(model) = args.get(1).map(PathBuf::from) else {
        eprintln!("usage: smoke <model.gguf> [max_tokens] [filler_messages] [stop_after_ms]");
        std::process::exit(2);
    };
    let max_tokens: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let exe = std::env::current_exe().expect("current exe");

    let t = Instant::now();
    let worker = WorkerHandle::spawn(&exe, &model).expect("spawn worker");
    let load_ms = worker
        .wait_ready(Duration::from_secs(300))
        .expect("model loads");
    println!(
        "loaded in {load_ms} ms (spawn to ready {} ms)",
        t.elapsed().as_millis()
    );

    // Optional third argument: add this many filler messages to measure a realistic prompt size.
    let pad: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let filler: String = (0..pad)
        .map(|i| format!("[S{}] 2026-02-{:02} 09:{:02}, Sam: Reminder that soccer practice moved to the north field this week.\n", i + 3, i % 28 + 1, i % 60))
        .collect();
    let req = GenerateRequest {
        system: "You answer questions about a parent's saved text messages. Use only the evidence. \
                 Cite each fact with its label like [S1]. If the evidence does not say, answer \"Not found.\""
            .into(),
        user: format!("Evidence:\n[S1] 2026-03-02 18:05, Alex: I'll pick the kids up at 6 on Friday.\n\
               [S2] 2026-03-06 19:40, Alex: Running late, there by 8.\n{filler}\n\
               Question: What time did Alex say he would pick up the kids on Friday, and did he?"
        ),
        max_tokens,
        temperature: 0.2,
        n_ctx: 8192,
        keep_prefix: false,
    };
    // Optional fourth argument: press Stop after this many milliseconds.
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(ms) = args.get(4).and_then(|s| s.parse::<u64>().ok()) {
        let c = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            c.store(true, Ordering::SeqCst);
        });
    }
    let mut text = String::new();
    let stopped = Instant::now();
    let result = worker.generate(
        &req,
        &mut |t| {
            print!("{t}");
            text.push_str(t);
        },
        &cancel,
    );
    let stats = match result {
        Ok(s) => s,
        Err(e) => {
            println!(
                "\n--- stopped: {e} ({} ms after start)",
                stopped.elapsed().as_millis()
            );
            // The same worker must still answer after a Stop.
            cancel.store(false, Ordering::SeqCst);
            let again = worker
                .generate(&req, &mut |t| print!("{t}"), &cancel)
                .expect("generate after stop");
            println!("\n--- after stop: {} tokens", again.tokens);
            return;
        }
    };
    println!();
    println!("---");
    let per_s = |n: u32, ms: u64| f64::from(n) * 1000.0 / ms.max(1) as f64;
    println!(
        "prompt: {} tokens in {} ms = {:.1} tok/s",
        stats.prompt_tokens,
        stats.prompt_ms,
        per_s(stats.prompt_tokens, stats.prompt_ms)
    );
    println!(
        "answer: {} tokens in {} ms = {:.1} tok/s",
        stats.tokens,
        stats.ms,
        per_s(stats.tokens, stats.ms)
    );
    worker.kill();
}
