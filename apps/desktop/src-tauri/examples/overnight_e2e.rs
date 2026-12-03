//! Drives the overnight review end to end on a FICTIONAL case made by `fictional_case`, with
//! the app's own Core, the real AI helper (the built app binary as the model worker), the
//! platform page reader and the real keep-awake. For checking a build on a developer's
//! computer; it prints what she would see.
//!
//! ```text
//! cargo run --example overnight_e2e -- start  <case folder> <config folder> <worker exe> [stop after N units]
//! cargo run --example overnight_e2e -- resume <case folder> <config folder> <worker exe>
//! ```
//!
//! `start` begins a fresh run and, after N finished units, ends the process at once without
//! any clean-up (as a crash or a power cut would). `resume` unlocks the case, checks the run
//! reads as stopped, presses Continue, waits for the end (the case locks itself), unlocks
//! again and reads the morning review: answers, months, Patterns (Keep this on one), the
//! counts and "Save a copy".

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use desktop::types::{PatternDecision, PatternMetricsQuery};
use desktop::{Core, CoreOptions, EventSink};
use vault_core::SecretString;

/// The fictional case's test passphrase (see `fictional_case.rs`).
const TEST_PASSPHRASE: &str = "fictional sample case passphrase 2026";

type Event = (String, serde_json::Value);

struct Sink(Mutex<Sender<Event>>);

impl EventSink for Sink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }
}

fn core(config: PathBuf, worker: PathBuf) -> (Arc<Core>, Receiver<Event>) {
    let mut opts = CoreOptions::new(config.clone(), config.join("work"));
    opts.worker_exe = Some(worker);
    let (tx, rx) = channel();
    let core = Core::new(opts, Arc::new(Sink(Mutex::new(tx)))).expect("core");
    (core, rx)
}

fn stages(p: &serde_json::Value) -> String {
    p["stages"]
        .as_array()
        .map(|s| {
            s.iter()
                .map(|st| {
                    format!(
                        "{}:{}{}",
                        st["number"],
                        st["state"].as_str().unwrap_or("?"),
                        st["note"]
                            .as_str()
                            .map(|n| format!(" ({n})"))
                            .unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .unwrap_or_default()
}

/// Prints progress lines as the activity changes; returns the done event.
fn follow(rx: &Receiver<Event>, stop_after: Option<u64>) -> serde_json::Value {
    let started = Instant::now();
    let mut last = String::new();
    let mut units = 0u64;
    let mut last_done: Option<serde_json::Value> = None;
    loop {
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(3600))
            .expect("events keep coming");
        match event.as_str() {
            "overnight-progress" => {
                let activity = payload["activity"].as_str().unwrap_or("").to_string();
                let done_now: u64 = payload["stages"]
                    .as_array()
                    .map(|s| {
                        s.iter()
                            .map(|st| st["units_done"].as_u64().unwrap_or(0))
                            .sum()
                    })
                    .unwrap_or(0);
                if activity != last {
                    println!(
                        "[{:>5.0}s] {activity}  | left {}-{} s | {:.0}% | {}",
                        started.elapsed().as_secs_f64(),
                        payload["time_left"]["low_s"],
                        payload["time_left"]["high_s"],
                        payload["fraction"].as_f64().unwrap_or(0.0) * 100.0,
                        payload["warning"].as_str().unwrap_or("")
                    );
                    last = activity;
                }
                if done_now != units {
                    units = done_now;
                    last_done = Some(payload.clone());
                    if stop_after.is_some_and(|n| units >= n) {
                        println!("STAGES {}", stages(&payload));
                        println!("KILL after {units} units (no clean-up, like a crash)");
                        std::process::exit(9);
                    }
                }
            }
            "overnight-done" => {
                if let Some(p) = last_done {
                    println!("STAGES {}", stages(&p));
                }
                return payload;
            }
            "locked" => println!("EVENT locked {payload}"),
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args[0].as_str();
    let case = PathBuf::from(&args[1]);
    let (core, rx) = core(PathBuf::from(&args[2]), PathBuf::from(&args[3]));
    let pass = SecretString::from(TEST_PASSPHRASE);
    core.vault_open(&case, &pass).expect("unlock");

    match mode {
        "start" => {
            core.assistant_acknowledge_notice().expect("notice");
            let plan = serde_json::to_value(core.overnight_plan().expect("plan")).expect("json");
            println!("PLAN counts {}", plan["counts"]);
            println!(
                "PLAN estimate {} speed {}",
                plan["estimate"], plan["speed"]["source"]
            );
            println!("PLAN needs {}", plan["needs"]);
            println!("PLAN stages {}", stages(&plan));
            println!("PLAN downloads {}", plan["downloads"]);
            let stop_after = args.get(4).and_then(|s| s.parse().ok());
            core.overnight_start(true).expect("start");
            let done = follow(&rx, stop_after);
            println!("DONE {done}");
        }
        "resume" => {
            let status =
                serde_json::to_value(core.overnight_status().expect("status")).expect("json");
            println!("STATUS after restart {}", status["run"]);
            let home = serde_json::to_value(core.case_overview().expect("home")).expect("json");
            println!("HOME path {}", home["path"]);
            println!("HOME overnight {}", home["overnight"]);
            core.overnight_start(false).expect("continue");
            let done = follow(&rx, None);
            println!("DONE {done}");
            // The case locked itself; unlock to read the review.
            std::thread::sleep(Duration::from_millis(500));
            core.vault_open(&case, &pass).expect("unlock again");
            let review = core.review_get().expect("review").expect("a review");
            let r = serde_json::to_value(&review).expect("json");
            println!("REVIEW headline {}", r["summary"]["headline"]);
            println!("REVIEW found {}", r["summary"]["found"]);
            println!("REVIEW look_first {}", r["summary"]["look_first"]);
            println!(
                "REVIEW safety {} partial {} left_out {}",
                r["safety"], r["partial"], r["left_out_note"]
            );
            for a in r["answers"].as_array().into_iter().flatten() {
                println!(
                    "ANSWER {} ({} sources)\n{}\n",
                    a["label"],
                    a["sources"].as_array().map_or(0, Vec::len),
                    a["text"].as_str().unwrap_or("")
                );
            }
            for m in r["months"].as_array().into_iter().flatten() {
                println!(
                    "MONTH {} msgs {} candidates {} safety {}",
                    m["label"], m["messages"], m["candidates"], m["safety"]
                );
                for n in m["notes"].as_array().into_iter().flatten() {
                    println!("   - {}", n["text"].as_str().unwrap_or(""));
                }
            }
            let cands = r["patterns"]["candidates"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for c in &cands {
                println!(
                    "PATTERN {} | {} | {} | from_me {} | \"{}\"",
                    c["category"],
                    c["sent_utc"],
                    c["sender_name"],
                    c["from_me"],
                    c["quote"].as_str().unwrap_or("")
                );
            }
            for c in r["checks"].as_array().into_iter().flatten() {
                println!("CHECK {} | {}", c["label"], c["detail"]);
            }
            if let Some(first) = cands.first() {
                let id = first["id"].as_str().expect("id");
                let kept = core.review_decide(id, PatternDecision::Keep).expect("keep");
                println!(
                    "KEPT {:?} -> tags {:?}",
                    kept.state,
                    core.tags_for(&kept.message_guid).expect("tags")
                );
                let undone = core.review_decide(id, PatternDecision::Undo).expect("undo");
                println!(
                    "UNDO {:?} -> tags {:?}",
                    undone.state,
                    core.tags_for(&undone.message_guid).expect("tags")
                );
            }
            let t = Instant::now();
            let metrics = core
                .patterns_metrics(PatternMetricsQuery::default())
                .expect("metrics");
            let m = serde_json::to_value(&metrics).expect("json");
            println!(
                "METRICS in {} ms: people {} months {}",
                t.elapsed().as_millis(),
                m["people"],
                m["months"]
            );
            for row in m["totals"].as_array().into_iter().flatten() {
                println!(
                    "   {} msgs {} bursts {} late {} pressure {} kept {} worth-a-look {}",
                    row["person"],
                    row["messages"],
                    row["bursts"],
                    row["late_night"],
                    row["pressure_runs"],
                    row["kept"],
                    row["candidates"]
                );
            }
            let dir = case.parent().expect("parent").join("copies");
            std::fs::create_dir_all(&dir).expect("dir");
            println!(
                "SAVED {}",
                core.review_save_copy(&dir).expect("save a copy")
            );
            let home = serde_json::to_value(core.case_overview().expect("home")).expect("json");
            println!("HOME path after reading {}", home["path"]);
            let report = core.vault_verify().expect("verify");
            println!("VERIFY ok {}", report.ok);
        }
        other => panic!("unknown mode {other}"),
    }
}
