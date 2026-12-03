#!/usr/bin/env bash
# Independent cross-check: writes an encrypted fixture with this crate's testkit and has the
# widely used Python library `iphone_backup_decrypt` (MIT, PyPI) open it and extract every
# file. Passes only if Python's bytes match what the fixture writer put in.
# This proves the fixture matches Apple's format as the rest of the world reads it.
# Not part of `cargo test` (needs Python and a package download).
#
# Usage: crosscheck_python.sh [venv dir]   (default: a fresh venv under $TMPDIR)
set -euo pipefail

CRATE_DIR="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$CRATE_DIR/../.." && pwd)"
VENV="${1:-${TMPDIR:-/tmp}/ios-backup-pyoracle}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
PASSWORD="test-password"

if [ ! -x "$VENV/bin/python" ]; then
  python3 -m venv "$VENV"
  "$VENV/bin/pip" install --quiet iphone_backup_decrypt
fi
echo "Python library: $("$VENV/bin/pip" show iphone_backup_decrypt | grep -E '^Version')"

cd "$WORKSPACE"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE/target-ios-backup}" \
  cargo run --quiet -p ios-backup --features testkit --example write_fixture -- \
  "$WORK/backup" "$PASSWORD" > "$WORK/expected.tsv"

"$VENV/bin/python" -I - "$WORK/backup" "$PASSWORD" "$WORK/expected.tsv" "$WORK/out" <<'PY'
import hashlib, os, sys
from iphone_backup_decrypt import EncryptedBackup

backup_dir, password, expected_tsv, out_dir = sys.argv[1:5]
backup = EncryptedBackup(backup_directory=backup_dir, passphrase=password)
backup.test_decryption()
failures = 0
checked = 0
with open(expected_tsv) as f:
    for line in f:
        domain, rel, want = line.rstrip("\n").split("\t")
        out = os.path.join(out_dir, hashlib.sha1(f"{domain}-{rel}".encode()).hexdigest())
        try:
            backup.extract_file(relative_path=rel, domain_like=domain, output_filename=out)
            with open(out, "rb") as fh:
                data = fh.read()
        except Exception as e:  # report and keep going
            print(f"FAIL {domain}/{rel}: {type(e).__name__}: {e}")
            failures += 1
            continue
        got = hashlib.sha256(data).hexdigest()
        checked += 1
        if got == want:
            print(f"OK   {domain}/{rel} ({len(data)} bytes) sha256 {got}")
        else:
            print(f"FAIL {domain}/{rel}: sha256 {got}, expected {want}")
            failures += 1

# A wrong password must be refused by the Python library too.
try:
    EncryptedBackup(backup_directory=backup_dir, passphrase="not-the-password").test_decryption()
    print("FAIL wrong password was accepted")
    failures += 1
except Exception as e:
    print(f"OK   wrong password refused ({type(e).__name__})")

print(f"{checked} files checked, {failures} failures")
sys.exit(1 if failures else 0)
PY
echo "CROSS-CHECK PASSED"
