//! Fictional fixtures only, built in the test: tiny MP4 headers, WAV files, Voice Memos
//! databases and iPhone backups (plain and encrypted) from `ios-backup`'s testkit.

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::America::New_York;
use ios_backup::testkit::{sample_device, write_backup};
use ios_backup::{Backup, SecretString};
use rusqlite::Connection;

use crate::*;

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, s)
        .single()
        .expect("valid")
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// `ftyp` + `moov/mvhd` (version 0 or 1) + a little `mdat`: no real sound, header only.
fn mp4(version: u8, created_unix: i64, timescale: u32, duration: u64) -> Vec<u8> {
    let created = (created_unix + 2_082_844_800) as u64;
    let mut mvhd = vec![version, 0, 0, 0];
    if version == 1 {
        mvhd.extend_from_slice(&created.to_be_bytes());
        mvhd.extend_from_slice(&created.to_be_bytes());
        mvhd.extend_from_slice(&timescale.to_be_bytes());
        mvhd.extend_from_slice(&duration.to_be_bytes());
    } else {
        mvhd.extend_from_slice(&(created as u32).to_be_bytes());
        mvhd.extend_from_slice(&(created as u32).to_be_bytes());
        mvhd.extend_from_slice(&timescale.to_be_bytes());
        mvhd.extend_from_slice(&(duration as u32).to_be_bytes());
    }
    mvhd.extend_from_slice(&[0u8; 80]);
    let mut out = bx(b"ftyp", b"M4A \0\0\0\0M4A isom");
    out.extend(bx(b"moov", &bx(b"mvhd", &mvhd)));
    out.extend(bx(b"mdat", &[0u8; 64]));
    out
}

/// 16 kHz mono 16-bit WAV of `ms` of silence, with optional extra chunks before `data`.
fn wav(ms: u32, extra: &[Vec<u8>]) -> Vec<u8> {
    let data_len = ms * 32;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&16_000u32.to_le_bytes());
    fmt.extend_from_slice(&32_000u32.to_le_bytes());
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let chunk = |id: &[u8; 4], body: &[u8]| {
        let mut c = id.to_vec();
        c.extend_from_slice(&(body.len() as u32).to_le_bytes());
        c.extend_from_slice(body);
        if body.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let mut body = b"WAVE".to_vec();
    body.extend(chunk(b"fmt ", &fmt));
    for e in extra {
        body.extend_from_slice(e);
    }
    body.extend(chunk(b"data", &vec![0u8; data_len as usize]));
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn riff_chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut c = id.to_vec();
    c.extend_from_slice(&(body.len() as u32).to_le_bytes());
    c.extend_from_slice(body);
    if body.len() % 2 == 1 {
        c.push(0);
    }
    c
}

#[test]
fn core_data_time_starts_in_2001() {
    assert_eq!(core_data_time(0.0), Some(utc(2001, 1, 1, 0, 0, 0)));
    assert_eq!(
        core_data_time(cd(utc(2025, 3, 14, 18, 2, 0)) + 0.5).map(|t| t.timestamp_millis()),
        Some(utc(2025, 3, 14, 18, 2, 0).timestamp_millis() + 500)
    );
    assert_eq!(core_data_time(f64::NAN), None);
}

#[test]
fn mvhd_version_0_and_1() {
    let t = utc(2025, 3, 14, 22, 2, 0);
    let v0 = mp4(0, t.timestamp(), 44_100, 44_100 * 125);
    assert_eq!(mp4_creation_time(&v0), Some(t));
    assert_eq!(header_duration_ms(&v0, Some("m4a")), Some(125_000));
    let v1 = mp4(1, t.timestamp(), 600, 600 * 7_200);
    assert_eq!(mp4_creation_time(&v1), Some(t));
    assert_eq!(header_duration_ms(&v1, Some("qta")), Some(7_200_000));
    // 0, or a time before 2001, is unknown.
    assert_eq!(mp4_creation_time(&mp4(0, -2_082_844_800, 600, 600)), None);
    assert_eq!(
        mp4_creation_time(&mp4(0, utc(1999, 5, 1, 0, 0, 0).timestamp(), 600, 600)),
        None
    );
    assert_eq!(mp4_creation_time(b"not an mp4 at all"), None);
    // A cut-off box is ignored, never a panic.
    assert_eq!(mp4_creation_time(&v1[..40]), None);
}

#[test]
fn every_file_name_pattern() {
    // 2025-03-14 18:02:00 in New York (EDT, UTC-4) is 22:02Z.
    let want = Some(utc(2025, 3, 14, 22, 2, 0));
    for name in [
        "20250314 180200.m4a",
        "20250314 180200-1A2B3C4D.m4a",
        "2025-03-14 18.02.00.mp3",
        "2025-03-14_18-02-00.wav",
        "20250314_180200.wav",
        "Recording_20250314_180200.m4a",
    ] {
        assert_eq!(time_from_file_name(name, New_York), want, "{name}");
    }
    for name in [
        "Kitchen talk.m4a",
        "20251399 180200.m4a",
        "1999-03-14_18-02-00.wav",
        "120250314_180200.wav",
    ] {
        assert_eq!(time_from_file_name(name, New_York), None, "{name}");
    }
    // 02:30 on 2025-03-09 does not exist in New York (clocks jump 02:00 -> 03:00): read as
    // 03:30 EDT, 07:30Z.
    assert_eq!(
        time_from_file_name("20250309 023000.m4a", New_York),
        Some(utc(2025, 3, 9, 7, 30, 0))
    );
    // The repeated hour in November is the earlier one (EDT).
    assert_eq!(
        time_from_file_name("20251102 013000.m4a", New_York),
        Some(utc(2025, 11, 2, 5, 30, 0))
    );
}

#[test]
fn the_header_wins_and_a_disagreeing_file_name_is_kept() {
    let header = utc(2025, 3, 15, 13, 40, 0);
    // The name says 3 days earlier, 09:40 New York time.
    let bytes = mp4(0, header.timestamp(), 600, 600 * 60);
    let t = recorded_time(Path::new("/x/20250312 094000.m4a"), &bytes, None, New_York);
    assert_eq!(t.source, TimeSource::Mp4Header);
    assert_eq!(t.utc, Some(header));
    assert!(t.needs_check);
    assert_eq!(
        t.note.as_deref(),
        Some("The file name says 2025-03-12 09:40 (case time)")
    );
    // Within 2 minutes: no check, no note.
    let bytes = mp4(0, utc(2025, 3, 12, 13, 41, 30).timestamp(), 600, 600);
    let t = recorded_time(Path::new("20250312 094000.m4a"), &bytes, None, New_York);
    assert_eq!(t.source, TimeSource::Mp4Header);
    assert!(!t.needs_check);
    assert_eq!(t.note, None);
    // A whole-hour (time zone only) difference still counts.
    let bytes = mp4(0, utc(2025, 3, 12, 14, 40, 0).timestamp(), 600, 600);
    assert!(recorded_time(Path::new("20250312 094000.m4a"), &bytes, None, New_York).needs_check);
}

#[test]
fn the_order_of_time_sources() {
    let silent = wav(500, &[]);
    // File name only.
    let t = recorded_time(
        Path::new("2025-03-14_18-02-00.wav"),
        &silent,
        None,
        New_York,
    );
    assert_eq!(t.source, TimeSource::FileName);
    assert_eq!(t.note.as_deref(), Some("Time read from the file name"));
    assert!(!t.needs_check);
    // A tag with a time of day beats the file name.
    let icrd = riff_chunk(
        b"LIST",
        &[
            b"INFO".as_slice(),
            &riff_chunk(b"ICRD", b"2025-03-14 18:00:00\0"),
        ]
        .concat(),
    );
    let tagged = wav(500, &[icrd]);
    let t = recorded_time(
        Path::new("2025-03-14_18-02-00.wav"),
        &tagged,
        None,
        New_York,
    );
    assert_eq!(t.source, TimeSource::Tag);
    assert_eq!(t.utc, Some(utc(2025, 3, 14, 22, 0, 0)));
    assert!(!t.needs_check, "2 minutes apart");
    // A date with no time of day is not enough.
    let date_only = riff_chunk(
        b"LIST",
        &[b"INFO".as_slice(), &riff_chunk(b"ICRD", b"2025-03-14\0")].concat(),
    );
    assert_eq!(
        tag_time(&wav(500, &[date_only]), Some("wav"), New_York),
        None
    );
    // BWF origination date and time.
    let mut bext = vec![0u8; 602];
    bext[320..330].copy_from_slice(b"2025-03-14");
    bext[330..338].copy_from_slice(b"18:02:00");
    let t = tag_time(
        &wav(500, &[riff_chunk(b"bext", &bext)]),
        Some("wav"),
        New_York,
    );
    assert_eq!(t, Some(utc(2025, 3, 14, 22, 2, 0)));
    // Nothing: the file's date on this computer, to check; else unknown.
    let modified =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_741_989_720);
    let t = recorded_time(
        Path::new("Kitchen talk.wav"),
        &silent,
        Some(modified),
        New_York,
    );
    assert_eq!(t.source, TimeSource::FileModified);
    assert!(t.needs_check);
    assert_eq!(
        t.note.as_deref(),
        Some("Time from the file's date on this computer: check it")
    );
    let t = recorded_time(Path::new("Kitchen talk.wav"), &silent, None, New_York);
    assert_eq!(
        (t.source, t.utc, t.needs_check),
        (TimeSource::Unknown, None, true)
    );
    assert_eq!(
        TimeSource::Mp4Header.words(),
        "Time from the recording file"
    );
}

#[test]
fn wav_length_from_the_header() {
    assert_eq!(
        header_duration_ms(&wav(1_250, &[]), Some("wav")),
        Some(1_250)
    );
    assert_eq!(header_duration_ms(b"RIFF....junk", Some("wav")), None);
}

#[test]
fn chosen_files_and_folders() {
    let dir = tempfile::tempdir().expect("tempdir");
    let d = dir.path();
    let write = |rel: &str| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, b"x").expect("write");
        p
    };
    write("talks/a.m4a");
    write("talks/b.MP3");
    write("talks/notes.txt");
    write("talks/.hidden.m4a");
    write("talks/sub/c.wav");
    write("talks/.secret/d.m4a");
    let txt = write("other.txt");
    let outside = write("elsewhere/e.m4a");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, d.join("talks/link.m4a")).expect("symlink");
    #[cfg(not(unix))]
    let _ = outside; // no symlink without admin rights on Windows
    let (found, skipped) = scan_paths(&[
        d.join("talks"),
        d.join("talks/a.m4a"),
        txt.clone(),
        d.join("missing.m4a"),
    ]);
    let names: Vec<String> = found
        .iter()
        .map(|f| {
            f.path
                .strip_prefix(d)
                .expect("inside")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(names, ["talks/a.m4a", "talks/b.MP3", "talks/sub/c.wav"]);
    assert_eq!(found[0].size_bytes, 1);
    let reasons: Vec<(PathBuf, String)> = skipped.into_iter().map(|s| (s.path, s.reason)).collect();
    assert_eq!(
        reasons,
        [
            (txt, "not a recording file the app can read".to_string()),
            (
                d.join("missing.m4a"),
                "not found or not readable".to_string()
            ),
        ]
    );
}

#[test]
fn file_facts_read_time_and_length() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("Recording_20250314_180200.m4a");
    std::fs::write(
        &p,
        mp4(0, utc(2025, 3, 14, 22, 2, 30).timestamp(), 1_000, 42_000),
    )
    .expect("write");
    let f = file_facts(&p, New_York).expect("facts");
    assert_eq!(f.time.source, TimeSource::Mp4Header);
    assert!(!f.time.needs_check);
    assert_eq!(f.duration_ms, Some(42_000));
    // A large MP4 with moov at the end: found by walking the boxes.
    let big = dir.path().join("big.m4a");
    let mut bytes = bx(b"ftyp", b"M4A \0\0\0\0M4A isom");
    let mdat_len = 9 * 1024 * 1024;
    bytes.extend(((mdat_len + 8) as u32).to_be_bytes());
    bytes.extend(b"mdat");
    bytes.extend(vec![0u8; mdat_len]);
    let header = mp4(1, utc(2025, 3, 14, 22, 2, 0).timestamp(), 600, 600 * 30);
    let moov_at = header.windows(4).position(|w| w == b"moov").expect("moov") - 4;
    let moov_len = u32::from_be_bytes(header[moov_at..moov_at + 4].try_into().expect("4")) as usize;
    bytes.extend_from_slice(&header[moov_at..moov_at + moov_len]);
    std::fs::write(&big, &bytes).expect("write");
    let probe = probe_bytes(&big).expect("probe");
    assert!(probe.len() < 1024, "only the moov box is read");
    let f = file_facts(&big, New_York).expect("facts");
    assert_eq!(f.time.utc, Some(utc(2025, 3, 14, 22, 2, 0)));
    assert_eq!(f.duration_ms, Some(30_000));
}

/// A Voice Memos database with `cols` (beyond Z_PK) and rows of `(column, value)` pairs.
fn memo_db(
    dir: &Path,
    name: &str,
    table: &str,
    cols: &[&str],
    rows: &[Vec<(&str, rusqlite::types::Value)>],
) -> Vec<u8> {
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).expect("open");
    let defs = cols;
    conn.execute_batch(&format!(
        "CREATE TABLE {table} (Z_PK INTEGER PRIMARY KEY, {});",
        defs.join(", ")
    ))
    .expect("create");
    for row in rows {
        let names: Vec<&str> = row.iter().map(|(c, _)| *c).collect();
        let marks: Vec<String> = (1..=row.len()).map(|i| format!("?{i}")).collect();
        let values: Vec<&dyn rusqlite::ToSql> =
            row.iter().map(|(_, v)| v as &dyn rusqlite::ToSql).collect();
        conn.execute(
            &format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(", "),
                marks.join(", ")
            ),
            values.as_slice(),
        )
        .expect("insert");
    }
    drop(conn);
    std::fs::read(&path).expect("read db")
}

fn text(s: &str) -> rusqlite::types::Value {
    rusqlite::types::Value::Text(s.into())
}
fn real(f: f64) -> rusqlite::types::Value {
    rusqlite::types::Value::Real(f)
}

/// Seconds since 2001 for a UTC time.
fn cd(t: DateTime<Utc>) -> f64 {
    (t.timestamp() - 978_307_200) as f64
}

const CLOUD_COLS: &[&str] = &[
    "ZDATE",
    "ZDURATION",
    "ZEVICTIONDATE",
    "ZCUSTOMLABEL",
    "ZCUSTOMLABELFORSORTING",
    "ZENCRYPTEDTITLE",
    "ZPATH",
    "ZUNIQUEID",
];

fn open(dir: &Path, password: Option<&str>, files: &[(&str, &str, &[u8])]) -> (Backup, PathBuf) {
    let backup_dir = dir.join("backup");
    write_backup(&backup_dir, password, &sample_device(), files).expect("write backup");
    let work = dir.join("work");
    std::fs::create_dir_all(&work).expect("work");
    let b = Backup::open(&backup_dir, password.map(SecretString::from), &work).expect("open");
    (b, work)
}

/// iOS 13/14 layout: `CloudRecordings.db` under `MediaDomain` `Media/Recordings/`.
fn cloud_backup(password: Option<&str>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let kitchen_t = utc(2025, 3, 14, 22, 2, 0);
    let school_t = utc(2025, 4, 2, 12, 15, 0);
    let db = memo_db(
        dir.path(),
        "CloudRecordings.db",
        "ZCLOUDRECORDING",
        CLOUD_COLS,
        &[
            vec![
                ("ZDATE", real(cd(kitchen_t))),
                ("ZDURATION", real(2_520.4)),
                ("ZCUSTOMLABEL", text("Kitchen talk")),
                (
                    "ZPATH",
                    text("/var/mobile/Media/Recordings/20250314 180200-1A2B3C4D.m4a"),
                ),
                ("ZUNIQUEID", text("11111111-2222-3333-4444-555555555555")),
            ],
            vec![
                ("ZDATE", real(cd(school_t))),
                ("ZDURATION", real(95.0)),
                ("ZENCRYPTEDTITLE", text("School pickup")),
                ("ZEVICTIONDATE", real(cd(utc(2025, 4, 3, 0, 0, 0)))),
                // Matched by file name, case insensitive.
                ("ZPATH", text("20250402 081500-9F9F.M4A")),
            ],
            vec![
                ("ZDATE", real(cd(utc(2025, 1, 5, 15, 0, 0)))),
                ("ZCUSTOMLABEL", text("Only in iCloud")),
                ("ZPATH", text("20250105 100000-AAAA.m4a")),
            ],
            vec![("ZCUSTOMLABEL", text("No path"))],
        ],
    );
    // The kitchen file's header says 3 days later (a re-encoded copy): Voice Memos wins, flagged.
    let kitchen = mp4(0, utc(2025, 3, 17, 22, 2, 0).timestamp(), 600, 600 * 2_520);
    let school = mp4(0, school_t.timestamp(), 600, 600 * 95);
    let loose = mp4(1, utc(2025, 2, 1, 20, 0, 0).timestamp(), 600, 600 * 12);
    let files: Vec<(&str, &str, &[u8])> = vec![
        ("MediaDomain", "Media/Recordings/CloudRecordings.db", &db),
        (
            "MediaDomain",
            "Media/Recordings/20250314 180200-1A2B3C4D.m4a",
            &kitchen,
        ),
        (
            "MediaDomain",
            "Media/Recordings/20250402 081500-9F9F.m4a",
            &school,
        ),
        (
            "MediaDomain",
            "Media/Recordings/20250201 150000-BEEF.m4a",
            &loose,
        ),
        (
            "MediaDomain",
            "Media/Recordings/Edit.composition/segment.m4a",
            &loose,
        ),
        (
            "MediaDomain",
            "Media/Recordings/Edit.composition/manifest.qta",
            &loose,
        ),
        ("MediaDomain", "Media/Recordings/notes.txt", b"not audio"),
        ("HomeDomain", "Library/SMS/sms.db", b"unrelated"),
    ];
    let (backup, work) = open(dir.path(), password, &files);
    let found = find_voice_memos(&backup, &work, New_York).expect("find");
    let titles: Vec<&str> = found.recordings.iter().map(|r| r.title.as_str()).collect();
    // Newest first; the composition's segment is its own .m4a and is offered too.
    assert_eq!(
        titles,
        [
            "School pickup",
            "Kitchen talk",
            "20250201 150000-BEEF",
            "segment"
        ],
        "{found:#?}"
    );
    assert_eq!(
        found.listed_not_in_backup, 2,
        "a row without its file and a row without a path"
    );
    let school_memo = &found.recordings[0];
    assert!(school_memo.recently_deleted);
    assert_eq!(school_memo.time.source, TimeSource::VoiceMemosDb);
    assert_eq!(school_memo.time.utc, Some(school_t));
    assert!(!school_memo.time.needs_check);
    assert_eq!(school_memo.duration_ms, Some(95_000));
    assert_eq!(
        school_memo.key,
        "MediaDomain/Media/Recordings/20250402 081500-9F9F.m4a"
    );
    let kitchen_memo = &found.recordings[1];
    assert!(!kitchen_memo.recently_deleted);
    assert_eq!(kitchen_memo.time.utc, Some(kitchen_t));
    assert!(kitchen_memo.time.needs_check, "header 3 days later");
    assert_eq!(
        kitchen_memo.time.note.as_deref(),
        Some("The recording file says 2025-03-17 18:02 (case time)")
    );
    assert_eq!(kitchen_memo.duration_ms, Some(2_520_400));
    let row: serde_json::Value =
        serde_json::from_str(kitchen_memo.source_row_json.as_deref().expect("row")).expect("json");
    assert_eq!(row["ZUNIQUEID"], "11111111-2222-3333-4444-555555555555");
    let loose_memo = &found.recordings[2];
    assert_eq!(loose_memo.source_row_json, None);
    assert_eq!(loose_memo.time.source, TimeSource::Mp4Header);
    assert_eq!(loose_memo.duration_ms, Some(12_000));
    assert_eq!(found.databases.len(), 1);
    assert_eq!(
        found.database_hashes.len(),
        if password.is_some() { 2 } else { 1 }
    );
    // Extracting gives the bytes as on the phone.
    let dest = work.join("out/kitchen.m4a");
    let hashed = extract_voice_memo(&backup, kitchen_memo, &dest).expect("extract");
    assert_eq!(std::fs::read(&dest).expect("read"), kitchen);
    assert_eq!(hashed.size_bytes, kitchen.len() as u64);
    assert_eq!(hashed.logical_path, kitchen_memo.key);
}

#[test]
fn cloud_recordings_in_media_domain_plain() {
    cloud_backup(None);
}

#[test]
fn cloud_recordings_in_media_domain_encrypted() {
    cloud_backup(Some("example-passcode"));
}

/// The app group layout with only `Recordings.db`, holding only some of the columns.
#[test]
fn recordings_db_only_in_the_app_group() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = memo_db(
        dir.path(),
        "Recordings.db",
        "ZRECORDING",
        &["ZDATE", "ZCUSTOMLABEL", "ZPATH"],
        &[vec![
            ("ZDATE", real(cd(utc(2025, 5, 6, 1, 0, 0)))),
            ("ZCUSTOMLABEL", text("Phone call notes")),
            ("ZPATH", text("Recordings/20250505 210000.m4a")),
        ]],
    );
    let audio = mp4(0, utc(2025, 5, 6, 1, 0, 20).timestamp(), 600, 600);
    let files: Vec<(&str, &str, &[u8])> = vec![
        (VOICE_MEMOS_DOMAIN, "Recordings/Recordings.db", &db),
        (VOICE_MEMOS_DOMAIN, "Recordings/20250505 210000.m4a", &audio),
    ];
    let (backup, work) = open(dir.path(), None, &files);
    let found = find_voice_memos(&backup, &work, New_York).expect("find");
    assert_eq!(found.recordings.len(), 1);
    let m = &found.recordings[0];
    assert_eq!(m.title, "Phone call notes");
    assert_eq!(m.time.source, TimeSource::VoiceMemosDb);
    assert!(
        !m.time.needs_check,
        "header and file name agree within 300 s"
    );
    assert!(!m.recently_deleted);
    assert_eq!(
        m.duration_ms,
        Some(1_000),
        "no ZDURATION column: from the header"
    );
    assert_eq!(found.listed_not_in_backup, 0);
}

/// Both databases in one place: `Recordings.db` adds only files `CloudRecordings.db` lacks.
#[test]
fn recordings_db_only_fills_gaps() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cloud = memo_db(
        dir.path(),
        "CloudRecordings.db",
        "ZCLOUDRECORDING",
        &["ZDATE", "ZCUSTOMLABEL", "ZPATH"],
        &[vec![
            ("ZDATE", real(cd(utc(2025, 6, 1, 12, 0, 0)))),
            ("ZCUSTOMLABEL", text("From the cloud list")),
            ("ZPATH", text("a.m4a")),
        ]],
    );
    let old = memo_db(
        dir.path(),
        "Recordings.db",
        "ZRECORDING",
        &["ZDATE", "ZCUSTOMLABEL", "ZPATH"],
        &[
            vec![
                ("ZCUSTOMLABEL", text("Old name for a")),
                ("ZPATH", text("a.m4a")),
            ],
            vec![
                ("ZDATE", real(cd(utc(2025, 6, 2, 12, 0, 0)))),
                ("ZCUSTOMLABEL", text("Only in the old list")),
                ("ZPATH", text("b.m4a")),
            ],
        ],
    );
    let audio = mp4(0, 0, 600, 600);
    let files: Vec<(&str, &str, &[u8])> = vec![
        (VOICE_MEMOS_DOMAIN, "Recordings/CloudRecordings.db", &cloud),
        (VOICE_MEMOS_DOMAIN, "Recordings/Recordings.db", &old),
        (VOICE_MEMOS_DOMAIN, "Recordings/a.m4a", &audio),
        (VOICE_MEMOS_DOMAIN, "Recordings/b.m4a", &audio),
    ];
    let (backup, work) = open(dir.path(), None, &files);
    let found = find_voice_memos(&backup, &work, New_York).expect("find");
    let titles: Vec<&str> = found.recordings.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Only in the old list", "From the cloud list"]);
    assert_eq!(found.databases.len(), 2);
}

#[test]
fn no_voice_memos_at_all() {
    let dir = tempfile::tempdir().expect("tempdir");
    let files: Vec<(&str, &str, &[u8])> = vec![("HomeDomain", "Library/SMS/sms.db", b"x")];
    let (backup, work) = open(dir.path(), None, &files);
    let found = find_voice_memos(&backup, &work, New_York).expect("find");
    assert!(found.recordings.is_empty());
    assert_eq!(found.listed_not_in_backup, 0);
    assert!(found.databases.is_empty());
}
