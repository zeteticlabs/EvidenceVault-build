//! Voice-note transcripts in exhibits: printed under their attachment with the machine-made
//! line and the notice, recorded in the custody JSON, never in the CSV. All data is fictional.

use chrono::{TimeZone, Utc};
use vault_core::hash::sha256_bytes;
use vault_core::model::Attachment;
use vault_core::{TRANSCRIPT_INCOMPLETE_NOTICE, Transcript, TranscriptSegment};

use crate::testkit::{loader, sample_input, sample_request};
use crate::tests::pdf_text_for_tests;
use crate::{
    ExhibitExtras, PacketMessage, PacketRole, TRANSCRIPT_EXHIBIT_LINE, TaggedPacket,
    TranscriptInput, exhibit_custody_json, render_exhibit_pdf, write_exhibit_csv,
};

const VOICE: &[u8] = b"OggS fictional voice note from Alex Example";

fn transcript(incomplete: bool) -> Transcript {
    Transcript {
        text: "Running ten minutes late. Riley left the blue backpack in my car.".into(),
        language: Some("en".into()),
        segments: vec![
            TranscriptSegment {
                start_ms: 400,
                end_ms: 2_100,
                text: "Running ten minutes late.".into(),
            },
            TranscriptSegment {
                start_ms: 64_300,
                end_ms: 67_900,
                text: "Riley left the blue backpack in my car.".into(),
            },
        ],
        engine: "sherpa-onnx 2.0.3".into(),
        model_id: "parakeet-v3-int8".into(),
        duration_ms: 68_000,
        created_utc: Utc
            .with_ymd_and_hms(2024, 4, 2, 9, 0, 0)
            .single()
            .expect("time"),
        incomplete,
    }
}

/// The sample transcript with a voice note (no typed text) on Alex's MSG-0002.
fn input_with_voice_note(t: Option<Transcript>) -> TranscriptInput {
    let (mut input, _) = sample_input();
    let sha = sha256_bytes(VOICE);
    input.attachments.push(Attachment {
        guid: "ATT-VOICE".into(),
        message_guid: "MSG-0002".into(),
        device_path: None,
        transfer_name: Some("PTT-20240303-WA0007.opus".into()),
        mime_type: Some("audio/ogg".into()),
        uti: None,
        size_bytes: Some(VOICE.len() as u64),
        sha256: Some(sha.clone()),
        local_path: None,
        rendition: None,
        missing: false,
    });
    for m in &mut input.messages {
        if m.guid == "MSG-0002" {
            m.attachment_guids.push("ATT-VOICE".into());
        }
    }
    if let Some(t) = t {
        input.transcripts.insert(sha, t);
    }
    input
}

#[test]
fn transcript_prints_under_its_audio_with_the_line_and_notice() {
    let (_, blobs) = sample_input();
    let input = input_with_voice_note(Some(transcript(false)));
    let req = sample_request();
    let pdf = render_exhibit_pdf(&input, &ExhibitExtras::default(), &req, &loader(&blobs))
        .expect("renders");
    let text = pdf_text_for_tests(&pdf.bytes);
    assert!(text.contains(TRANSCRIPT_EXHIBIT_LINE), "{text}");
    assert!(
        text.contains(
            "Machine transcript made on this computer by parakeet-v3-int8 (sherpa-onnx 2.0.3); \
             it may contain errors and is not the original recording."
        ),
        "{text}"
    );
    assert!(text.contains("0:00 Running ten minutes late."), "{text}");
    assert!(
        text.contains("1:04 Riley left the blue backpack in my car."),
        "{text}"
    );
    // Under the attachment line, after the message's own text.
    let att = text
        .find("PTT-20240303-WA0007.opus")
        .expect("attachment line");
    let line = text.find(TRANSCRIPT_EXHIBIT_LINE).expect("line");
    assert!(att < line);
    assert!(!text.contains(TRANSCRIPT_INCOMPLETE_NOTICE));

    // The custody record lists it with the vault's content digest.
    let custody =
        exhibit_custody_json(&input, &ExhibitExtras::default(), &req, &pdf).expect("custody");
    let list = custody["transcripts"].as_array().expect("transcripts");
    assert_eq!(list.len(), 1);
    let t = &list[0];
    let expected = transcript(false);
    assert_eq!(t["attachment_sha256"], sha256_bytes(VOICE).0);
    assert_eq!(t["model_id"], "parakeet-v3-int8");
    assert_eq!(t["engine"], "sherpa-onnx 2.0.3");
    assert_eq!(t["text"], expected.text);
    assert_eq!(t["incomplete"], false);
    assert_eq!(t["content_sha256"], expected.content_sha256().0);
    assert_eq!(t["notice"], expected.notice());
    assert_eq!(custody["counts"]["transcripts"], 1);
    let att = custody["attachments"]
        .as_array()
        .expect("attachments")
        .iter()
        .find(|a| a["guid"] == "ATT-VOICE")
        .expect("voice attachment");
    assert_eq!(att["transcript_in_pdf"], true);

    // The chronology names it as machine-made, after the attachment.
    let rows = crate::chronology_rows(
        &input,
        &ExhibitExtras::default(),
        &req,
        &pdf,
        None,
        &crate::ItemAnnotations::default(),
    )
    .expect("rows");
    let row = rows
        .iter()
        .find(|r| r.item_id == "MSG-0002")
        .expect("voice row");
    assert!(
        row.what.contains(
            "[Attachment: PTT-20240303-WA0007.opus]\n[Machine-made transcript: check it against \
             the audio] Running ten minutes late."
        ),
        "{}",
        row.what
    );

    // The CSV keeps the messages as sent: transcripts are not message text.
    let mut csv = Vec::new();
    write_exhibit_csv(
        &input,
        &ExhibitExtras::default(),
        &req,
        Some(&pdf),
        &mut csv,
    )
    .expect("csv");
    assert!(!String::from_utf8_lossy(&csv).contains("blue backpack"));
}

#[test]
fn incomplete_transcripts_say_so_and_untranscribed_audio_has_none() {
    let (_, blobs) = sample_input();
    let req = sample_request();
    let input = input_with_voice_note(Some(transcript(true)));
    let pdf = render_exhibit_pdf(&input, &ExhibitExtras::default(), &req, &loader(&blobs))
        .expect("renders");
    let text = pdf_text_for_tests(&pdf.bytes);
    assert!(text.contains(TRANSCRIPT_INCOMPLETE_NOTICE), "{text}");
    let custody =
        exhibit_custody_json(&input, &ExhibitExtras::default(), &req, &pdf).expect("custody");
    assert_eq!(custody["transcripts"][0]["incomplete"], true);

    let input = input_with_voice_note(None);
    let pdf = render_exhibit_pdf(&input, &ExhibitExtras::default(), &req, &loader(&blobs))
        .expect("renders");
    let text = pdf_text_for_tests(&pdf.bytes);
    assert!(text.contains("PTT-20240303-WA0007.opus"));
    assert!(!text.contains(TRANSCRIPT_EXHIBIT_LINE));
    let custody =
        exhibit_custody_json(&input, &ExhibitExtras::default(), &req, &pdf).expect("custody");
    assert_eq!(custody["transcripts"], serde_json::json!([]));
    assert_eq!(custody["counts"]["transcripts"], 0);
}

#[test]
fn a_packet_carries_only_its_own_transcripts() {
    let (_, blobs) = sample_input();
    let req = sample_request();
    let input = input_with_voice_note(Some(transcript(false)));
    let packet = |guid: &str| ExhibitExtras {
        packet: Some(TaggedPacket {
            context_messages: 0,
            selected_by_tags: vec!["Missed Exchange".into()],
            messages: vec![PacketMessage {
                guid: guid.into(),
                role: PacketRole::Selected,
                tags: vec!["Missed Exchange".into()],
                omitted_before: 0,
                omitted_after: 0,
            }],
        }),
        documents: Vec::new(),
        recordings: Vec::new(),
    };

    let without = packet("MSG-0004");
    let pdf = render_exhibit_pdf(&input, &without, &req, &loader(&blobs)).expect("renders");
    assert!(!pdf_text_for_tests(&pdf.bytes).contains(TRANSCRIPT_EXHIBIT_LINE));
    let custody = exhibit_custody_json(&input, &without, &req, &pdf).expect("custody");
    assert_eq!(custody["transcripts"], serde_json::json!([]));

    let with = packet("MSG-0002");
    let pdf = render_exhibit_pdf(&input, &with, &req, &loader(&blobs)).expect("renders");
    assert!(pdf_text_for_tests(&pdf.bytes).contains("blue backpack in my car"));
    let custody = exhibit_custody_json(&input, &with, &req, &pdf).expect("custody");
    assert_eq!(custody["transcripts"].as_array().map(Vec::len), Some(1));
}

#[test]
fn clock_reads_minutes_and_hours() {
    assert_eq!(crate::view::clock(0), "0:00");
    assert_eq!(crate::view::clock(64_300), "1:04");
    assert_eq!(crate::view::clock(3_725_000), "1:02:05");
}
