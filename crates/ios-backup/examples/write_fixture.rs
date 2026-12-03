//! Writes a fictional backup fixture and a JSON list of its files, for the Python
//! cross-check script (`scripts/crosscheck_python.sh`).
//!
//! Usage: `write_fixture <backup dir> [password]`

use std::path::PathBuf;

use ios_backup::testkit::{sample_device, write_backup};

/// Files in the fixture: (domain, relative path, contents).
fn fixture_files() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let big: Vec<u8> = (0..(3 * 1024 * 1024 + 7))
        .map(|i| (i * 31 % 256) as u8)
        .collect();
    vec![
        (
            "HomeDomain",
            "Library/SMS/sms.db",
            b"SQLite format 3\0 fictional messages for Alex Example".to_vec(),
        ),
        (
            "HomeDomain",
            "Library/AddressBook/AddressBook.sqlitedb",
            b"fictional contacts: Jordan Sample +1 555 0142".to_vec(),
        ),
        (
            "MediaDomain",
            "Library/SMS/Attachments/ab/11/AAAA-1111/IMG_0001.HEIC",
            big,
        ),
        (
            "MediaDomain",
            "Library/SMS/Attachments/cd/22/BBBB/exact16bytes.txt",
            b"0123456789abcdef".to_vec(),
        ),
        ("HomeDomain", "Library/Notes/empty.txt", Vec::new()),
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(
        args.next()
            .ok_or("usage: write_fixture <backup dir> [password]")?,
    );
    let password = args.next();
    let files = fixture_files();
    let refs: Vec<(&str, &str, &[u8])> = files
        .iter()
        .map(|(d, p, b)| (*d, *p, b.as_slice()))
        .collect();
    write_backup(&dir, password.as_deref(), &sample_device(), &refs)?;
    // One line per file: domain, relative path, SHA-256 of the contents (tab-separated).
    for (domain, rel, bytes) in &files {
        println!("{domain}\t{rel}\t{}", vault_core::hash::sha256_bytes(bytes));
    }
    Ok(())
}
