//! Makes a FICTIONAL case for trying the real app end to end (the overnight review included):
//! four months of WhatsApp messages between Jordan Sample (her) and Alex Example, written as a
//! chat export and brought in through the app's own import, plus one page picture whose text is
//! left for the overnight review to read. Every person and word is made up.
//!
//! Usage (from `apps/desktop/src-tauri`):
//!
//! ```text
//! cargo run --example fictional_case -- <parent folder> [config folder]
//! ```
//!
//! The case is unlocked with [`TEST_PASSPHRASE`] (a test value for this fictional case only).
//! With a config folder (the app's own, e.g. `~/Library/Application Support/app.evidencevault.desktop`)
//! the case is listed under "Recent cases" when the app opens; quit the app first.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use desktop::types::ChatExportChoices;
use desktop::{Core, CoreOptions, EventSink};
use vault_core::SecretString;

/// The fictional case's passphrase (test only; nothing real is behind it).
pub const TEST_PASSPHRASE: &str = "fictional sample case passphrase 2026";

struct Sink(Mutex<Sender<(String, serde_json::Value)>>);

impl EventSink for Sink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }
}

fn wait(rx: &Receiver<(String, serde_json::Value)>, done_event: &str) -> serde_json::Value {
    loop {
        let (event, payload) = rx
            .recv_timeout(Duration::from_secs(600))
            .expect("the import finished");
        if event == done_event {
            return payload;
        }
    }
}

/// One day of the fictional conversation: (day of month, time, sender, text).
type Line = (u32, &'static str, &'static str, &'static str);

const ALEX: &str = "Alex Example";
const ME: &str = "Jordan Sample";

/// Four months, oldest first. Ordinary planning most of the time, with some sharp messages
/// from both parents so the Patterns pass has something to look at.
fn months() -> Vec<(u32, u32, Vec<Line>)> {
    vec![
        (
            2026,
            8,
            vec![
                (
                    2,
                    "09:12",
                    ALEX,
                    "Can you bring Sam and Riley at 5 on Friday?",
                ),
                (2, "09:20", ME, "Yes, 5 works. I'll pack Riley's swim bag."),
                (
                    6,
                    "18:40",
                    ALEX,
                    "Riley said the dentist moved to the 14th.",
                ),
                (6, "18:45", ME, "Thanks, I'll take her. It's at 3:30."),
                (
                    9,
                    "20:05",
                    ALEX,
                    "I'm keeping them an extra night, I already told them.",
                ),
                (
                    9,
                    "20:07",
                    ME,
                    "That isn't the schedule. They're due back Sunday at 6.",
                ),
                (9, "20:10", ALEX, "You don't decide that. I do."),
                (9, "20:11", ALEX, "Stop texting me about it."),
                (
                    10,
                    "18:02",
                    ME,
                    "They're back, thank you. Sam forgot his reading folder.",
                ),
                (14, "16:10", ME, "Dentist went fine, no cavities."),
                (
                    20,
                    "07:55",
                    ALEX,
                    "School supply list is on the fridge at my place, I'll send a photo.",
                ),
                (21, "12:30", ME, "Got it, I'll buy the calculator for Sam."),
                (
                    27,
                    "19:20",
                    ALEX,
                    "Back to school night is Thursday at 6. Are you going?",
                ),
                (27, "19:25", ME, "Yes, I'll meet you there."),
            ],
        ),
        (
            2026,
            9,
            vec![
                (
                    3,
                    "08:15",
                    ME,
                    "Riley has a fever, I'm keeping her home today.",
                ),
                (
                    3,
                    "08:40",
                    ALEX,
                    "Why didn't you call me first? Where are you taking her?",
                ),
                (3, "08:41", ALEX, "Answer me."),
                (3, "08:42", ALEX, "Who is at the house with you?"),
                (3, "08:44", ALEX, "I want a picture of her right now."),
                (
                    3,
                    "08:50",
                    ME,
                    "She's on the couch resting. The pediatrician can see her at 11.",
                ),
                (
                    5,
                    "23:48",
                    ALEX,
                    "You are a terrible mother and everyone knows it.",
                ),
                (5, "23:51", ALEX, "Pathetic."),
                (
                    5,
                    "23:53",
                    ALEX,
                    "You'll never see them on weekends again if you keep this up.",
                ),
                (6, "00:02", ALEX, "Don't bother replying."),
                (
                    6,
                    "09:30",
                    ME,
                    "Please keep messages about the kids' schedule.",
                ),
                (
                    7,
                    "10:15",
                    ALEX,
                    "I'm sorry about the other night. You're an amazing mom. I'll take you both to dinner, anything you want.",
                ),
                (
                    12,
                    "17:00",
                    ALEX,
                    "Soccer practice is moved to Tuesdays at 4:30.",
                ),
                (12, "17:10", ME, "Okay, I can do pickup on Tuesdays."),
                (
                    19,
                    "14:25",
                    ME,
                    "Sam's teacher wants a meeting next week about reading.",
                ),
                (
                    19,
                    "15:00",
                    ALEX,
                    "That's because you never read with him. It's your fault he's behind.",
                ),
                (
                    26,
                    "11:00",
                    ALEX,
                    "Tell your mom she needs to stop lying to you about me.",
                ),
            ],
        ),
        (
            2026,
            10,
            vec![
                (
                    1,
                    "18:05",
                    ALEX,
                    "I need the kids this Saturday for my cousin's wedding.",
                ),
                (
                    1,
                    "18:20",
                    ME,
                    "Saturday is my day, but you can have them. Can I have the next Saturday instead?",
                ),
                (1, "18:22", ALEX, "Fine."),
                (8, "07:45", ALEX, "Riley's inhaler is in her backpack."),
                (
                    10,
                    "09:00",
                    ME,
                    "I'm at the school, nobody picked Sam up yesterday at 3.",
                ),
                (10, "09:30", ALEX, "I never said I'd pick him up yesterday."),
                (
                    15,
                    "20:30",
                    ME,
                    "You said on the 8th that you'd pick him up on Thursday.",
                ),
                (
                    18,
                    "21:12",
                    ME,
                    "If you're late again I'm keeping them next weekend, I'm done waiting.",
                ),
                (18, "21:15", ALEX, "Do whatever you want."),
                (
                    24,
                    "13:10",
                    ALEX,
                    "Halloween: I'll take them trick or treating from 5 to 8.",
                ),
                (24, "13:20", ME, "Sounds good. Riley wants to be a dragon."),
            ],
        ),
        (
            2026,
            11,
            vec![
                (
                    2,
                    "16:00",
                    ME,
                    "Parent teacher conference is the 12th at 4.",
                ),
                (2, "16:30", ALEX, "I'll be there."),
                (7, "22:58", ALEX, "Where were you tonight?"),
                (7, "23:01", ALEX, "I drove past and your car wasn't there."),
                (7, "23:02", ALEX, "Who were you with?"),
                (7, "23:04", ALEX, "Answer me."),
                (
                    7,
                    "23:20",
                    ME,
                    "I was at my sister's with the kids. Please don't drive by my house.",
                ),
                (
                    12,
                    "17:20",
                    ALEX,
                    "The teacher said Sam is doing better with reading.",
                ),
                (12, "17:25", ME, "Yes, he's been reading every night."),
                (
                    20,
                    "10:00",
                    ALEX,
                    "Thanksgiving: I have them Thursday until Friday at noon like the schedule says.",
                ),
                (20, "10:05", ME, "Yes. I'll pick them up Friday at noon."),
                (28, "12:10", ME, "Picked them up, thank you."),
            ],
        ),
    ]
}

/// The conversation as an Android chat export (`dd/mm/yyyy, HH:MM - Name: text`).
fn export_text() -> String {
    let mut out = String::from(
        "01/08/2026, 09:00 - Messages and calls are end-to-end encrypted. Only people in this \
         chat can read, listen to, or share them. Learn more.\n",
    );
    for (year, month, lines) in months() {
        for (day, time, who, text) in lines {
            out.push_str(&format!(
                "{day:02}/{month:02}/{year}, {time} - {who}: {text}\n"
            ));
        }
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let parent = PathBuf::from(
        args.next()
            .ok_or("usage: fictional_case <parent folder> [config folder]")?,
    );
    let scratch = parent.join(".fictional-case-work");
    let config = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| scratch.join("config"));
    fs::create_dir_all(&parent)?;
    fs::create_dir_all(&scratch)?;

    let mut opts = CoreOptions::new(config.clone(), scratch.join("work"));
    // The page picture's text is left for the overnight review's stage 2.
    opts.ocr = false;
    let (tx, rx) = channel();
    let core = Core::new(opts, Arc::new(Sink(Mutex::new(tx))))?;
    core.acknowledge_disclaimer()?;
    let open = core.vault_create(
        &parent,
        "Sample v. Example (fictional)",
        &SecretString::from(TEST_PASSPHRASE),
    )?;

    let export = scratch.join("WhatsApp Chat with Alex Example.txt");
    fs::write(&export, export_text())?;
    let job = core.chat_export_import(
        export.clone(),
        ChatExportChoices {
            owner_name: Some(ME.into()),
            time_zone: Some("America/Chicago".into()),
            date_order: Some(ingest_whatsapp::DateOrder::DayFirst),
        },
    )?;
    let done = wait(&rx, "import-done");
    if !done["error"].is_null() {
        return Err(format!("import failed: {done}").into());
    }
    let _ = job;

    let page = scratch.join("Pickup note.png");
    fs::write(
        &page,
        include_bytes!("../../../../crates/ingest-docs/testdata/ocr-sample.png"),
    )?;
    core.documents_import(vec![page.to_string_lossy().into_owned()])?;
    let done = wait(&rx, "docs-done");
    if !done["error"].is_null() {
        return Err(format!("document import failed: {done}").into());
    }

    let home = core.case_overview()?;
    println!(
        "{}: {} messages, {} documents",
        open.path, home.overview.message_count, home.overview.document_count
    );
    core.lock_case(desktop::types::LockReason::User);
    drop(core);
    let _ = fs::remove_dir_all(Path::new(&scratch));
    Ok(())
}
