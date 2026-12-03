#!/usr/bin/env bash
# Independent cross-check against the open-source WhatsApp-Chat-Exporter (KnugiHK, MIT, PyPI
# "whatsapp-chat-exporter"):
#   1. writes this crate's fictional iPhone backup (ChatStorage.sqlite + contacts + media) and
#      Android chat export, and imports both with this crate (example `crosscheck_dump`);
#   2. has WhatsApp-Chat-Exporter read the same backup folder (`-i -b`) and the same export
#      text (`-e`);
#   3. compares message counts, who sent each message, times, texts, media hashes and replies.
# Known, intended differences are listed by name and do not fail the check.
# Not part of `cargo test` (needs Python and a package download).
#
# Usage: crosscheck_python.sh [venv dir]   (default: a fresh venv under $TMPDIR)
set -euo pipefail

CRATE_DIR="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$CRATE_DIR/../.." && pwd)"
VENV="${1:-${TMPDIR:-/tmp}/whatsapp-pyoracle}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

if [ ! -x "$VENV/bin/wtsexporter" ]; then
  python3 -m venv "$VENV"
  "$VENV/bin/pip" install --quiet whatsapp-chat-exporter
fi
echo "Python tool: whatsapp-chat-exporter $("$VENV/bin/pip" show whatsapp-chat-exporter | sed -n 's/^Version: //p')"

cd "$WORKSPACE"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE/target-desktop}" \
  cargo run --quiet -p ingest-whatsapp --features testkit --example crosscheck_dump -- \
  "$WORK/ours" > "$WORK/ours.json"

# The Python tool writes into its working folder.
mkdir -p "$WORK/py-backup" "$WORK/py-export"
(cd "$WORK/py-backup" && "$VENV/bin/wtsexporter" -i -b "$WORK/ours/backup" -j result.json \
  --no-html > log.txt 2>&1) || { cat "$WORK/py-backup/log.txt"; exit 1; }

# Its export reader takes the .txt with the media next to it and asks who "you" are (we
# answer "n" for the first sender, so the other name becomes the owner). Its command line
# writes no JSON for exports, so its parser is called as a library; the parsing is its own.
"$VENV/bin/python" -I - "$WORK/ours.json" "$WORK/py-export" <<'PY'
import json, sys, zipfile
ours, dest = sys.argv[1:3]
zipfile.ZipFile(json.load(open(ours))["export_path"]).extractall(dest)
PY
(cd "$WORK/py-export" && printf 'n\n' | TZ=UTC "$VENV/bin/python" -I -c '
import glob, json
from Whatsapp_Chat_Exporter import exported_handler
from Whatsapp_Chat_Exporter.data_model import ChatCollection
data = ChatCollection()
exported_handler.messages(glob.glob("*.txt")[0], data, False)
json.dump({k: c.to_json() for k, c in data.items()}, open("result.json", "w"), default=str)
' > log.txt 2>&1) || { cat "$WORK/py-export/log.txt"; exit 1; }

"$VENV/bin/python" -I - "$WORK/ours.json" "$WORK/py-backup" "$WORK/py-export" <<'PY'
import datetime as dt, hashlib, json, os, sys

ours_path, py_backup, py_export = sys.argv[1:4]
ours = json.load(open(ours_path))
failures, checked, known = [], 0, []

def ts(s):
    return dt.datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()

def check(ok, what):
    global checked
    checked += 1
    print(("OK   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)

# ---------------------------------------------------------------- backup
ex = ours["backup"]
py = json.load(open(os.path.join(py_backup, "result.json")))
atts = {a["guid"]: a for a in ex["attachments"]}
by_guid = {m["guid"]: m for m in ex["messages"]}
for chat in ex["chats"]:
    jid = chat["guid"].removeprefix("whatsapp:")
    pchat = py.get(jid)
    check(pchat is not None, f"backup chat {jid} found by both")
    if pchat is None:
        continue
    mine = {m["source_rowid"]: m for m in ex["messages"] if m["chat_guid"] == chat["guid"]}
    theirs = {int(k): v for k, v in pchat["messages"].items()}
    dropped = sorted(set(mine) - set(theirs))
    for pk in dropped:
        m = mine[pk]
        if (m["subject"] or "").startswith("WhatsApp notice (event code"):
            known.append(f"row {pk}: group notice with only an event code; the Python tool drops it, we keep it labelled")
        else:
            check(False, f"backup row {pk} only in ours")
    check(not (set(theirs) - set(mine)), f"backup chat {jid}: no messages only in the Python tool")
    check(len(mine) - len(dropped) == len(theirs),
          f"backup chat {jid}: {len(theirs)} messages in both (ours {len(mine)}, {len(dropped)} known extra)")
    for pk in sorted(set(mine) & set(theirs)):
        m, p = mine[pk], theirs[pk]
        where = f"backup row {pk}"
        check(bool(m["is_from_me"]) == bool(p["from_me"]), f"{where}: from me = {bool(p['from_me'])}")
        check(abs(ts(m["sent_utc"]) - float(p["timestamp"])) < 0.002, f"{where}: time {m['sent_utc']}")
        if chat["is_group"] and not m["is_from_me"] and m["sender"] != "whatsapp:system":
            user = m["sender"].split("@")[0]
            their_name = (py.get(m["sender"]) or {}).get("name")
            check(p["sender"] in (user, their_name), f"{where}: sender {m['sender']} (Python: {p['sender']})")
        data = p.get("data")
        if m["unsent"]:
            check(data == "Message deleted", f"{where}: deleted for everyone")
        elif m["attachment_guids"]:
            a = atts[m["attachment_guids"][0]]
            if a["missing"]:
                if data == "The media is missing":
                    check(True, f"{where}: media missing in both")
                else:
                    check(data is None, f"{where}: media never downloaded (Python shows nothing)")
                    known.append(f"row {pk}: {m['subject']}: we keep a labelled entry; the Python tool shows an empty message")
            else:
                path = os.path.join(py_backup, "AppDomainGroup-group.net.whatsapp.WhatsApp.shared", data)
                digest = hashlib.sha256(open(path, "rb").read()).hexdigest() if os.path.isfile(path) else None
                check(digest == a["sha256"], f"{where}: media {a['transfer_name']} sha256 {a['sha256'][:12]}… same bytes")
                check((m["text"] or None) == (p.get("caption") or None), f"{where}: caption {m['text']!r}")
        elif (m["subject"] or "").startswith("Contact card:"):
            check("Example Pediatrics" in (data or "") and "Example Pediatrics" in m["subject"], f"{where}: contact card name")
        elif (m["subject"] or "") == "WhatsApp notice":
            check(data == f"The group name changed to {m['text']}", f"{where}: group subject change {m['text']!r}")
        elif (m["subject"] or "").startswith("Location:"):
            check(data is None, f"{where}: location (Python shows nothing)")
            known.append(f"row {pk}: location: we show the coordinates and place; the Python tool shows an empty message")
        else:
            want = (m["text"] or "").replace("\n", "<br>")
            check(data == want, f"{where}: text {m['text']!r}")
        if m["reply_to_guid"]:
            target = by_guid.get(m["reply_to_guid"], {})
            check(p.get("quoted_data") == target.get("text"),
                  f"{where}: replies to {target.get('text')!r} (Python: {p.get('quoted_data')!r})")
        elif p.get("reply"):
            check(False, f"{where}: Python sees a reply we do not")

# ---------------------------------------------------------------- export (Android .txt)
ex = ours["export"]
py = json.load(open(os.path.join(py_export, "result.json")))
pmsgs = list(py["ExportedChat"]["messages"].values())
mine = ex["messages"]
check(len(mine) == len(pmsgs), f"export: {len(pmsgs)} messages in both (ours {len(mine)})")
for m, p in zip(mine, pmsgs):
    where = f"export line {m['source_rowid']}"
    check(abs(ts(m["sent_utc"]) - float(p["timestamp"])) < 0.002, f"{where}: time {m['sent_utc']}")
    if m["sender"] == "whatsapp:system":
        check(bool(p.get("meta")) and p["data"].strip() == m["text"], f"{where}: notice")
        continue
    check(bool(m["is_from_me"]) == bool(p["from_me"]), f"{where}: from me = {bool(p['from_me'])}")
    data = (p.get("data") or "").replace("<br>", "\n")
    if m["unsent"]:
        check(data.strip() == "This message was deleted", f"{where}: deleted for everyone")
    elif m["attachment_guids"]:
        a = ex["attachments"][0]
        path = os.path.join(py_export, p["data"])
        digest = hashlib.sha256(open(path, "rb").read()).hexdigest() if os.path.isfile(path) else None
        check(bool(p.get("media")) and digest == a["sha256"],
              f"{where}: attached {a['transfer_name']}, same bytes")
    elif (m["subject"] or "").startswith("Media not included"):
        check(bool(p.get("meta")) and p.get("mime") == "media", f"{where}: media omitted")
    else:
        check(data.strip() == (m["text"] or "").strip(), f"{where}: text {m['text']!r}")

print()
for k in known:
    print("KNOWN", k)
print(f"{checked} checks, {len(failures)} failures, {len(known)} known differences")
sys.exit(1 if failures else 0)
PY
echo "CROSS-CHECK PASSED"
