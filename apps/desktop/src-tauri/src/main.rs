// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Evidence Vault desktop app entry point.

fn main() {
    // The assistant's model worker is this same executable started with a hidden flag. It must be
    // dispatched before Tauri starts: it has no window and talks to the app over stdin/stdout.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == local_llm::WORKER_FLAG) {
        let model = args
            .next()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        local_llm::run_worker(&model);
    }
    desktop::run();
}
