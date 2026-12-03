//! SHA-256 helpers used by every crate.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::model::{HashedFile, Sha256Hex};

/// SHA-256 of a byte slice.
pub fn sha256_bytes(bytes: &[u8]) -> Sha256Hex {
    Sha256Hex(hex::encode(Sha256::digest(bytes)))
}

/// Streams a file through SHA-256. Opens it read-only.
pub fn sha256_file(path: &Path) -> io::Result<(Sha256Hex, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((Sha256Hex(hex::encode(hasher.finalize())), total))
}

/// Hashes a file and labels it with `logical_path`.
pub fn hash_file(path: &Path, logical_path: impl Into<String>) -> io::Result<HashedFile> {
    let (sha256, size_bytes) = sha256_file(path)?;
    Ok(HashedFile {
        logical_path: logical_path.into(),
        sha256,
        size_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digest() {
        assert_eq!(
            sha256_bytes(b"abc").0,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
