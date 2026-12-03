"""Speed benchmark for the overnight estimate (docs/OVERNIGHT.md), run on the CPU-only Windows CI runner.

Two commands:

  python bench.py fetch <models_dir>
      Downloads the pinned assistant model (gemma4-e4b in crates/local-llm/src/catalog.rs) and
      the pinned speech model files (PARAKEET_V3_INT8 in crates/transcribe/src/catalog.rs) with
      curl, and checks every SHA-256. The pins are read from those files, so there is one
      source of truth.

  python bench.py run <evidence-vault.exe> <transcribe_bench.exe> <models_dir> <voice.wav> <out.json> [recording-bench.json]
      1. Starts `evidence-vault.exe --assistant-worker <gguf>` exactly as the app does and sends
         the same request twice: the real system prompt (crates/case-assistant/src/prompt.rs)
         with about 2,000 tokens of fictional evidence lines, and a starter question. The first
         run also pages the model in from disk ("cold"); the second is the steady speed used
         for the estimate ("warm"); the slower of the two is used. The second asks the worker
         to keep its context (`keep_prefix`, docs/OVERNIGHT.md section 2.7), and a third, short
         request with the same system prompt and another question checks that the worker then
         reads only the new part (`cached_tokens`), as the overnight run relies on. Threads:
         the worker's own choice (2 on the 2-vCPU runner, 4 on her 4-core/8-thread laptop).
      2. Runs `transcribe_bench.exe <parakeet_dir> <voice.wav>` (sherpa-onnx, 4 threads).
      3. Writes the numbers, the "her laptop" defaults (x1.5) and the typical-case estimate to
         <out.json>, and a Markdown table to $GITHUB_STEP_SUMMARY when set. With the two-voice
         test's recording_bench output it adds s_per_separate_minute (docs/RECORDINGS.md 9).

Everything in the prompt is fictional (Alex Example, Jordan Sample, Sam and Riley).
"""

import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LLM_CATALOG = ROOT / "crates/local-llm/src/catalog.rs"
SPEECH_CATALOG = ROOT / "crates/transcribe/src/catalog.rs"
PROMPT_RS = ROOT / "crates/case-assistant/src/prompt.rs"

LLM_ID = "gemma4-e4b"
SPEECH_DIR = "parakeet-v3-int8"
SPEAKERS_DIR = "speakers-v1"
HER_LAPTOP_FACTOR = 1.5
TIMEOUT_S = 3600

# docs/OVERNIGHT.md section 8: the typical case and the work units the estimate counts.
TYPICAL = {
    "messages": 10_000,
    "voice_notes": 40,
    "voice_note_avg_s": 45,
    "document_pages": 30,
    # Recorded conversations (docs/RECORDINGS.md section 5.2): none in the typical case, so
    # the estimate is unchanged; the formula below matches the app's.
    "recording_minutes": 0,
}


def llm_pin():
    text = LLM_CATALOG.read_text(encoding="utf-8")
    block = text[text.index(f'id: "{LLM_ID}"') :]
    get = lambda key: re.search(key + r': "([^"]+)"', block).group(1)  # noqa: E731
    size = int(re.search(r"size: ([\d_]+)", block).group(1).replace("_", ""))
    return {"file_name": get("file_name"), "url": get("url"), "sha256": get("sha256"), "size": size}


def catalog_pins(text):
    pat = re.compile(
        r'file_name: "([^"]+)",\s*url: "([^"]+)",\s*size: ([\d_]+),\s*sha256: "([0-9a-f]{64})"'
    )
    return [
        {"file_name": m[0], "url": m[1], "size": int(m[2].replace("_", "")), "sha256": m[3]}
        for m in pat.findall(text)
    ]


def catalog_parts():
    """The catalog split at SPEAKER_MODELS: (Parakeet's part, the speaker files' part)."""
    text = SPEECH_CATALOG.read_text(encoding="utf-8")
    head, sep, tail = text.partition("pub const SPEAKER_MODELS")
    assert sep, "SPEAKER_MODELS not found in the speech catalog"
    return head, tail.partition("pub const CATALOG")[0]


def speech_pins():
    pins = catalog_pins(catalog_parts()[0])
    assert len(pins) == 4, f"expected 4 Parakeet files, found {len(pins)}"
    return pins


def speaker_pins():
    pins = catalog_pins(catalog_parts()[1])
    assert len(pins) == 3, f"expected 3 speaker files, found {len(pins)}"
    return pins


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 22), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch_one(pin, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists() and dest.stat().st_size == pin["size"] and sha256_of(dest) == pin["sha256"]:
        print(f"have {dest.name}")
        return
    started = time.time()
    subprocess.run(
        ["curl", "-L", "--fail", "--retry", "3", "-sS", "-o", str(dest), pin["url"]], check=True
    )
    got = sha256_of(dest)
    if got != pin["sha256"] or dest.stat().st_size != pin["size"]:
        raise SystemExit(f"{dest.name}: SHA-256 {got} / size {dest.stat().st_size} do not match the pin")
    mb = pin["size"] / 1e6
    print(f"got {dest.name}: {mb:.0f} MB in {time.time() - started:.0f} s, SHA-256 ok")


def fetch(models_dir):
    models = Path(models_dir)
    llm = llm_pin()
    fetch_one(llm, models / llm["file_name"])
    for pin in speech_pins():
        fetch_one(pin, models / SPEECH_DIR / pin["file_name"])
    for pin in speaker_pins():
        fetch_one(pin, models / SPEAKERS_DIR / pin["file_name"])


def system_prompt_template():
    text = PROMPT_RS.read_text(encoding="utf-8")
    m = re.search(r'SYSTEM_PROMPT_TEMPLATE: &str = r##"(.*?)"##;', text, re.S)
    return m.group(1).replace("{APP_NAME}", "Evidence Vault")


def evidence_lines(n=36):
    """About 2,000 tokens of fictional item lines in the app's own format."""
    them, you = "Alex Example", "You"
    texts = [
        (them, "I'm running late again, traffic on the bridge. Be there around 6:40 instead of 6."),
        (you, "OK. Sam has a spelling test tomorrow so please make sure the homework folder comes back."),
        (them, "Can we swap this weekend for next weekend? My sister Jordan Sample is visiting."),
        (you, "That works if you take Riley to the dentist on the 14th at 3:30. I can't leave work."),
        (them, "Fine. Send me the address of the dentist and the insurance card photo."),
        (you, "Sent both. Riley's inhaler is in the front pocket of the blue backpack."),
        (them, "Why do you always change the plan at the last minute? This is the third time."),
        (you, "I asked on Monday. Here is the message where you said yes to the swap."),
        (them, "I didn't see it. Pickup at the school gate at 3:15 then."),
        (you, "Sam's teacher wants a meeting on Thursday at 8:15. Can you come?"),
        (them, "I can't make Thursday. Tell her Friday works for me after 4."),
        (you, "She said Friday at 4:30. I'll be there too."),
    ]
    lines = []
    day, minute = 1, 0
    for i in range(n):
        who, text = texts[i % len(texts)]
        to = you if who == them else them
        month = 3 + (i // 30)
        day = 1 + (i * 2) % 28
        minute = (minute + 37) % 60
        hour = 7 + (i * 5) % 14
        lines.append(
            f"[S{i + 1}] | 2024-{month:02d}-{day:02d} {hour:02d}:{minute:02d} | message (iMessage) "
            f"| {who} -> {to} | {text}"
        )
    return "\n".join(lines)


def run_worker(exe, gguf, requests):
    """Sends each request in turn to one worker: (load ms, done messages, answers, wall s)."""
    proc = subprocess.Popen(
        [exe, "--assistant-worker", gguf],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    timer = threading.Timer(TIMEOUT_S, proc.kill)
    timer.start()
    ready_ms, results, answers = None, [], []
    started = time.time()
    for request in requests:
        proc.stdin.write(json.dumps(request) + "\n")
        proc.stdin.flush()
        tokens = []
        for line in proc.stdout:
            line = line.strip()
            if not line:
                continue
            msg = json.loads(line)
            if "ready" in msg:
                ready_ms = msg.get("ms")
                print(f"model loaded in {ready_ms} ms", flush=True)
            elif "token" in msg:
                tokens.append(msg["token"])
            elif "done" in msg:
                results.append(msg)
                print(f"run {len(results)}: {msg}", flush=True)
                break
            elif "error" in msg:
                raise SystemExit(f"worker error: {msg}")
        answers.append("".join(tokens))
    proc.stdin.close()
    proc.wait(timeout=120)
    timer.cancel()
    if len(results) != len(requests):
        raise SystemExit("the worker stopped before answering every run")
    return ready_ms, results, answers, time.time() - started


def rates(done):
    pt, pms, gt, gms = done["prompt_tokens"], done["prompt_ms"], done["tokens"], done["ms"]
    return {
        "prompt_tokens": pt,
        "prompt_ms": pms,
        "generated_tokens": gt,
        "generate_ms": gms,
        "prompt_tokens_per_s": round(pt / (pms / 1000), 2),
        "generated_tokens_per_s": round(gt / (gms / 1000), 2) if gms else None,
    }


def estimate(unit):
    """The typical-case estimate, docs/OVERNIGHT.md section 2.5 (same formula as the app)."""
    t = TYPICAL
    p1k, gen, audio_min, page = (
        unit["s_per_1k_prompt_tokens"],
        unit["s_per_generated_token"],
        unit["s_per_audio_minute"],
        unit["s_per_document_page"],
    )
    # Stage 2: document pictures.
    docs_s = t["document_pages"] * page
    # Stage 3: voice notes and recordings (+ one model load); recordings are also told apart.
    voice_minutes = t["voice_notes"] * t["voice_note_avg_s"] / 60
    separate_min = unit.get("s_per_separate_minute") or 0.0
    voice_s = (
        unit["speech_load_s"]
        + (voice_minutes + t["recording_minutes"]) * audio_min
        + t["recording_minutes"] * separate_min
    )
    # Stage 4: eight starter questions, 350 answer tokens each. The worker keeps the shared
    # system prompt (1,150 tokens) in its cache, so only the first question reads it.
    starters_s = 1.15 * p1k + 8 * (2.05 * p1k + 350 * gen)
    # Stage 5: month by month. Messages in the AI pass after the code filter (70%), 24 tokens
    # each (compact lines grouped by day), in batches of 2,000 tokens (+50 for the batch's own header);
    # the 650-token instructions are cached after the first batch. Answers: 180 tokens on
    # average (capped at 260).
    batches = -(-int(t["messages"] * 0.7 * 24) // 2000)
    readthrough_s = 0.65 * p1k + batches * (2.05 * p1k + 180 * gen)
    load_s = unit["llm_load_s"]
    total = docs_s + voice_s + starters_s + readthrough_s + load_s
    return {
        "typical_case": t,
        "readthrough_batches": batches,
        "stage_minutes": {
            "documents": round(docs_s / 60, 1),
            "voice_notes": round(voice_s / 60, 1),
            "starter_questions": round(starters_s / 60, 1),
            "month_by_month_and_patterns": round(readthrough_s / 60, 1),
            "assistant_model_load": round(load_s / 60, 1),
        },
        "total_hours": round(total / 3600, 2),
        # What the before card shows: [base x 1.1, base x 1.5].
        "range_hours": [round(total * 1.1 / 3600, 1), round(total * 1.5 / 3600, 1)],
    }


def run(exe, tbench, models_dir, wav, out, recording_json=None):
    models = Path(models_dir)
    gguf = str(models / llm_pin()["file_name"])
    system = system_prompt_template().replace("{ITEMS}", evidence_lines())
    user = "Make a timeline of missed or late exchanges"

    def request(question, keep_prefix, max_tokens=300):
        return {
            "op": "generate",
            "system": system,
            "user": question,
            "max_tokens": max_tokens,
            "temperature": 0.0,
            "n_ctx": 8192,
            "keep_prefix": keep_prefix,
        }

    requests = [
        request(user, False),
        request(user, True),
        request("What did each parent ask to change in the schedule?", True, max_tokens=32),
    ]
    ready_ms, results, answers, wall = run_worker(exe, gguf, requests)
    answer = answers[1]
    cold, warm = rates(results[0]), rates(results[1])
    cached = results[2]
    # The third request shares the system prompt: the worker must take it from its cache.
    if (cached.get("cached_tokens") or 0) < warm["prompt_tokens"] // 2:
        raise SystemExit(f"the worker did not keep the shared instructions: {cached}")
    # The slower of the two runs (CI machines vary from minute to minute).
    slow = {
        "prompt_tokens_per_s": min(cold["prompt_tokens_per_s"], warm["prompt_tokens_per_s"]),
        "generated_tokens_per_s": min(cold["generated_tokens_per_s"], warm["generated_tokens_per_s"]),
    }

    proc = subprocess.run(
        [tbench, str(models / SPEECH_DIR), wav], capture_output=True, text=True, encoding="utf-8"
    )
    if proc.returncode != 0:
        raise SystemExit(f"transcribe_bench failed: {proc.stderr}")
    speech = json.loads(proc.stdout.strip().splitlines()[-1])

    measured = {
        "s_per_1k_prompt_tokens": round(1000 / slow["prompt_tokens_per_s"], 2),
        "s_per_generated_token": round(1 / slow["generated_tokens_per_s"], 3),
        "s_per_audio_minute": round(speech["rtf"] * 60, 2),
        # Not measured in CI (Windows OCR); a cautious default the app's speed test replaces.
        "s_per_document_page": 3.0,
        "llm_load_s": round((ready_ms or 0) / 1000, 1),
        "speech_load_s": round(speech["load_ms"] / 1000, 1),
    }
    # The two-voice test's separation time (recording_bench), per minute of audio.
    recording = None
    if recording_json:
        lines = [
            l for l in Path(recording_json).read_text(encoding="utf-8-sig").splitlines() if l.strip()
        ]
        recording = json.loads(lines[-1])
        measured["s_per_separate_minute"] = round(
            recording["separate_s"] / (recording["audio_s"] / 60), 2
        )
    # x1.5 slows a 4-thread runner down to her 15 W laptop chip. A runner with fewer threads
    # than the 4 the app uses on her laptop is already slower than her laptop: x1.0.
    factor = HER_LAPTOP_FACTOR if (os.cpu_count() or 0) >= 4 else 1.0
    her = {k: round(v * factor, 3) for k, v in measured.items()}
    report = {
        "runner": {
            "os": platform.platform(),
            "processor": platform.processor(),
            "logical_cpus": os.cpu_count(),
            "github_sha": os.environ.get("GITHUB_SHA"),
            "github_run": os.environ.get("GITHUB_RUN_ID"),
        },
        "assistant": {
            "model": LLM_ID,
            "load_ms": ready_ms,
            "cold": cold,
            "warm": warm,
            "answer_preview": answer[:400],
            "wall_s": round(wall, 1),
            # `prompt_tokens` counts the whole prompt; the worker read only the part not cached.
            "cached_request": {
                "prompt_tokens": cached["prompt_tokens"],
                "cached_tokens": cached.get("cached_tokens"),
                "tokens_read": cached["prompt_tokens"] - (cached.get("cached_tokens") or 0),
                "prompt_ms": cached["prompt_ms"],
            },
        },
        "speech": speech,
        "recording": (
            {k: recording[k] for k in ("audio_s", "transcribe_s", "separate_s", "voices")}
            if recording
            else None
        ),
        "per_unit_ci": measured,
        "per_unit_her_laptop": her,
        "her_laptop_factor": factor,
        "estimate_ci": estimate(measured),
        "estimate_her_laptop": estimate(her),
    }
    Path(out).write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report, indent=2))

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        e = report["estimate_her_laptop"]
        rows = [
            ("Logical CPUs", report["runner"]["logical_cpus"]),
            ("Assistant model load", f"{ready_ms} ms"),
            ("Prompt (cold, first run)", f"{cold['prompt_tokens']} tokens, {cold['prompt_tokens_per_s']} tokens/s"),
            ("Prompt (warm)", f"{warm['prompt_tokens']} tokens, {warm['prompt_tokens_per_s']} tokens/s"),
            ("Generation (warm)", f"{warm['generated_tokens']} tokens, {warm['generated_tokens_per_s']} tokens/s"),
            (
                "Same instructions, new question",
                f"{cached.get('cached_tokens')} of {cached['prompt_tokens']} prompt tokens from the cache, "
                f"the rest read in {cached['prompt_ms']} ms",
            ),
            ("Speech model load", f"{speech['load_ms']} ms"),
            ("Voice note", f"{speech['audio_ms'] / 1000:.1f} s audio, RTF {speech['rtf']:.3f}"),
            (f"Her laptop defaults (x{factor}), typical case", f"{e['range_hours'][0]} to {e['range_hours'][1]} h"),
        ]
        if recording:
            rows.append(
                (
                    "Telling voices apart (two-voice test)",
                    f"{recording['audio_s']:.1f} s audio in {recording['separate_s']:.1f} s; "
                    f"s_per_separate_minute {measured['s_per_separate_minute']} CI, "
                    f"{her['s_per_separate_minute']} her laptop",
                )
            )
        with open(summary, "a", encoding="utf-8") as f:
            f.write("## Overnight speed benchmark (CPU only)\n\n| | |\n|---|---|\n")
            for k, v in rows:
                f.write(f"| {k} | {v} |\n")
            f.write("\nStage minutes on her laptop: " + json.dumps(e["stage_minutes"]) + "\n")
            f.write(f"\nTranscript: {speech['text'][:300]}\n")


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "fetch":
        fetch(sys.argv[2])
    elif len(sys.argv) in (7, 8) and sys.argv[1] == "run":
        run(*sys.argv[2:])
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
