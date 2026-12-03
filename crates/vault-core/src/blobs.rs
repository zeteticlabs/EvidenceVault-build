//! Blobs larger than memory should hold: the chunked `EVB2` format (docs/RECORDINGS.md 2.2).
//!
//! Files up to [`WHOLE_READ_MAX_BYTES`] are read once, hashed and sealed whole (`EVB1`, as
//! before). Larger files are hashed and encrypted streaming, 1 MiB at a time, into `EVB2`
//! (AES-256-GCM STREAM, last chunk flagged), so a recording file is never held in memory, let
//! alone twice. [`Vault::open_blob_reader`] reads either format piece by piece and checks the
//! plaintext SHA-256 when it reaches the end.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use chrono::Utc;
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

use crate::config::BLOBS_DIR;
use crate::crypto::{
    self, BLOB2_MAGIC, Key32, STREAM_CHUNK, STREAM_HEADER_LEN, StreamOpener, StreamSealer, TAG_LEN,
};
use crate::error::{Result, VaultError};
use crate::model::Sha256Hex;
use crate::timefmt::fmt_ts;
use crate::vault::{BlobOutcome, Vault, blob_path, store_file_blob, to_i64};

/// Files up to this size are read once and sealed whole (`EVB1`); larger ones are streamed
/// into `EVB2`.
pub const WHOLE_READ_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Largest file copied into the vault at all (16 GiB).
pub const BLOB_MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// True when the blob file at `path` is a chunked `EVB2` blob.
pub(crate) fn is_chunked(path: &Path, sha256: &Sha256Hex) -> Result<bool> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(VaultError::BlobMissing(sha256.clone()));
        }
        Err(e) => return Err(e.into()),
    };
    let mut magic = [0u8; 4];
    match f.read_exact(&mut magic) {
        Ok(()) => Ok(&magic == BLOB2_MAGIC),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Reads a blob reader to the end into `out`, turning its errors back into vault errors.
pub(crate) fn read_all(reader: &mut BlobReader, out: &mut Vec<u8>, sha: &Sha256Hex) -> Result<()> {
    reader
        .read_to_end(out)
        .map(|_| ())
        .map_err(|e| reader_error(e, sha))
}

fn reader_error(e: io::Error, sha: &Sha256Hex) -> VaultError {
    if e.kind() == io::ErrorKind::InvalidData {
        VaultError::BlobTampered(sha.clone())
    } else {
        VaultError::Io(e)
    }
}

/// Reads `buf.len()` bytes or until the end of the file; returns how many were read.
fn read_full(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// A blob's plaintext, read piece by piece. Fails with `InvalidData` when a chunk does not
/// authenticate, the blob was cut short, or the bytes do not hash to the blob's SHA-256.
pub struct BlobReader {
    inner: Inner,
}

enum Inner {
    Whole(io::Cursor<Vec<u8>>),
    Chunked(Box<Chunked>),
}

struct Chunked {
    file: File,
    opener: Option<StreamOpener>,
    /// Sealed bytes of the chunk read ahead (not yet decrypted).
    ahead: Vec<u8>,
    /// Decrypted bytes not yet handed out, from `pos`.
    plain: Vec<u8>,
    pos: usize,
    hasher: Sha256,
    expected: String,
    done: bool,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

impl Chunked {
    /// Decrypts the next chunk into `plain`. Returns false at the end.
    fn fill(&mut self) -> io::Result<bool> {
        if self.done {
            return Ok(false);
        }
        let mut next = vec![0u8; STREAM_CHUNK + TAG_LEN];
        let n = read_full(&mut self.file, &mut next)?;
        next.truncate(n);
        let current = std::mem::replace(&mut self.ahead, next);
        let is_last = self.ahead.is_empty();
        if current.len() < TAG_LEN {
            return Err(bad("the blob was cut short"));
        }
        let plain = if is_last {
            let opener = self.opener.take().ok_or_else(|| bad("blob read twice"))?;
            self.done = true;
            opener.last(&current)
        } else {
            if current.len() != STREAM_CHUNK + TAG_LEN {
                return Err(bad("the blob was cut short"));
            }
            self.opener
                .as_mut()
                .ok_or_else(|| bad("blob read twice"))?
                .next(&current)
        }
        .ok_or_else(|| bad("the blob failed authentication"))?;
        self.hasher.update(&plain);
        self.plain = plain;
        self.pos = 0;
        if self.done {
            let actual = hex::encode(std::mem::take(&mut self.hasher).finalize());
            if actual != self.expected {
                return Err(bad("the blob does not hash to its name"));
            }
        }
        Ok(true)
    }
}

impl Read for BlobReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Inner::Whole(c) => c.read(buf),
            Inner::Chunked(c) => {
                while c.pos >= c.plain.len() {
                    if !c.fill()? {
                        return Ok(0);
                    }
                }
                let n = buf.len().min(c.plain.len() - c.pos);
                buf[..n].copy_from_slice(&c.plain[c.pos..c.pos + n]);
                c.pos += n;
                Ok(n)
            }
        }
    }
}

impl Vault {
    /// Opens a blob for reading piece by piece (either format). An `EVB1` blob is decrypted
    /// and checked at once; an `EVB2` blob a chunk at a time, its SHA-256 checked at the end.
    pub fn open_blob_reader(&self, sha256: &Sha256Hex) -> Result<BlobReader> {
        let path = blob_path(&self.dir.join(BLOBS_DIR), sha256)?;
        if !is_chunked(&path, sha256)? {
            return Ok(BlobReader {
                inner: Inner::Whole(io::Cursor::new(self.read_blob(sha256)?)),
            });
        }
        let mut file = File::open(&path)?;
        let mut header = [0u8; STREAM_HEADER_LEN];
        file.read_exact(&mut header)
            .map_err(|_| VaultError::BlobTampered(sha256.clone()))?;
        let opener = StreamOpener::new(&self.blob_key, &sha256.0, &header)
            .ok_or_else(|| VaultError::BlobTampered(sha256.clone()))?;
        let mut first = vec![0u8; STREAM_CHUNK + TAG_LEN];
        let n = read_full(&mut file, &mut first)?;
        first.truncate(n);
        Ok(BlobReader {
            inner: Inner::Chunked(Box::new(Chunked {
                file,
                opener: Some(opener),
                ahead: first,
                plain: Vec::new(),
                pos: 0,
                hasher: Sha256::new(),
                expected: sha256.0.clone(),
                done: false,
            })),
        })
    }

    /// Re-hashes one blob without holding a chunked one in memory.
    pub(crate) fn check_blob(&self, sha256: &Sha256Hex) -> Result<()> {
        let path = blob_path(&self.dir.join(BLOBS_DIR), sha256)?;
        if !is_chunked(&path, sha256)? {
            return self.read_blob(sha256).map(|_| ());
        }
        let mut reader = self.open_blob_reader(sha256)?;
        io::copy(&mut reader, &mut io::sink())
            .map(|_| ())
            .map_err(|e| reader_error(e, sha256))
    }
}

/// Stores the file at `path` as a blob under `expected` (its SHA-256, taken by the caller),
/// checking the hash while it encrypts. Small files go through [`store_file_blob`] (`EVB1`);
/// larger ones are streamed into `EVB2`. Nothing is stored when the bytes do not match.
pub(crate) fn store_large_or_small(
    tx: &Transaction<'_>,
    blobs_dir: &Path,
    key: &Key32,
    path: &Path,
    expected: &Sha256Hex,
) -> Result<BlobOutcome> {
    let size = match fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) => return Ok(BlobOutcome::Unreadable(e.kind().to_string())),
    };
    if size > BLOB_MAX_BYTES {
        return Ok(BlobOutcome::Unreadable("too large to copy".into()));
    }
    if size <= WHOLE_READ_MAX_BYTES {
        return store_file_blob(tx, blobs_dir, key, path, Some(expected));
    }
    let file_path = blob_path(blobs_dir, expected)?;
    let known = tx
        .query_row(
            "SELECT 1 FROM blobs WHERE sha256 = ?1",
            [&expected.0],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if known && file_path.is_file() {
        return Ok(BlobOutcome::Stored {
            sha256: expected.clone(),
            new: false,
        });
    }
    let mut src = match File::open(path) {
        Ok(f) => f,
        Err(e) => return Ok(BlobOutcome::Unreadable(e.kind().to_string())),
    };
    let suffix = hex::encode(crypto::random_bytes::<8>()?);
    let tmp = blobs_dir.join(format!(".tmp-{suffix}-{}.bin", expected.0));
    let result = (|| -> Result<Option<(Sha256Hex, u64)>> {
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let (mut sealer, header) = StreamSealer::new(key, &expected.0)?;
        out.write_all(&header)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut current = vec![0u8; STREAM_CHUNK];
        let n = match read_full(&mut src, &mut current) {
            Ok(n) => n,
            Err(_) => return Ok(None),
        };
        current.truncate(n);
        loop {
            let mut next = vec![0u8; STREAM_CHUNK];
            let k = match read_full(&mut src, &mut next) {
                Ok(k) => k,
                Err(_) => return Ok(None),
            };
            next.truncate(k);
            hasher.update(&current);
            total += current.len() as u64;
            if next.is_empty() {
                out.write_all(&sealer.last(&current)?)?;
                break;
            }
            out.write_all(&sealer.next(&current)?)?;
            current = next;
        }
        out.sync_all()?;
        Ok(Some((Sha256Hex(hex::encode(hasher.finalize())), total)))
    })();
    let (actual, total) = match result {
        Ok(Some(v)) => v,
        Ok(None) => {
            let _ = fs::remove_file(&tmp);
            return Ok(BlobOutcome::Unreadable("read error".into()));
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if &actual != expected {
        let _ = fs::remove_file(&tmp);
        return Ok(BlobOutcome::Mismatch {
            expected: expected.clone(),
            actual,
        });
    }
    fs::rename(&tmp, &file_path)?;
    tx.execute(
        "INSERT OR IGNORE INTO blobs (sha256, size_bytes, stored_at_utc) VALUES (?1, ?2, ?3)",
        params![actual.0, to_i64(total, "blob size")?, fmt_ts(&Utc::now())],
    )?;
    Ok(BlobOutcome::Stored {
        sha256: actual,
        new: true,
    })
}
