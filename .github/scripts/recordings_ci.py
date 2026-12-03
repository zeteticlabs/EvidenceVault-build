"""Two-voice test for recorded conversations (docs/RECORDINGS.md section 9), Windows CI only.

Two commands:

  python recordings_ci.py join <turns.json> <out.wav> <truth.json>
      Joins the per-turn 16 kHz mono 16-bit WAVs written by the text-to-speech step, with
      0.7 s of silence between turns, and writes the truth: [{voice: "A"|"B", start_ms,
      end_ms, text}].

  python recordings_ci.py check <truth.json> <recording-bench.json>
      Reads recording_bench's JSON line and asserts: two voices; each truth voice maps (by
      most time covered) to a different app voice; at least 7 of 8 truth turns have their
      majority time on the right voice; at least 90% of truth speech time is on the right
      voice; every turn's text is non-empty. On failure it prints truth and turns side by side.

Everything spoken is fictional (Alex Example and Jordan Sample).
"""

import json
import sys
import wave
from pathlib import Path

RATE = 16_000
GAP_MS = 700


def read_json(path):
    # PowerShell may write a byte-order mark.
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def join(turns_json, out_wav, truth_json):
    turns = read_json(turns_json)
    if isinstance(turns, dict):
        turns = [turns]
    silence = b"\x00\x00" * (RATE * GAP_MS // 1000)
    frames = bytearray()
    truth = []
    for i, t in enumerate(turns):
        with wave.open(t["wav"], "rb") as w:
            if (w.getframerate(), w.getnchannels(), w.getsampwidth()) != (RATE, 1, 2):
                raise SystemExit(f"{t['wav']}: expected 16 kHz mono 16-bit")
            data = w.readframes(w.getnframes())
        if i:
            frames += silence
        start_ms = len(frames) // 2 * 1000 // RATE
        frames += data
        end_ms = len(frames) // 2 * 1000 // RATE
        seconds = (end_ms - start_ms) / 1000
        print(f"turn {i + 1} ({t['voice']}): {seconds:.1f} s")
        if not 2.0 <= seconds <= 10.0:
            print(f"  note: turn {i + 1} is {seconds:.1f} s (aimed for 3 to 8 s)")
        truth.append({"voice": t["voice"], "start_ms": start_ms, "end_ms": end_ms, "text": t["text"]})
    with wave.open(out_wav, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(bytes(frames))
    Path(truth_json).write_text(json.dumps(truth, indent=2), encoding="utf-8")
    print(f"{out_wav}: {len(frames) / 2 / RATE:.1f} s, {len(truth)} turns")


def overlap(a0, a1, b0, b1):
    return max(0, min(a1, b1) - max(a0, b0))


def time_by_voice(truth_turn, app_turns):
    by = {}
    for t in app_turns:
        o = overlap(truth_turn["start_ms"], truth_turn["end_ms"], t["start_ms"], t["end_ms"])
        if o:
            by[t["voice"]] = by.get(t["voice"], 0) + o
    return by


def side_by_side(truth, bench):
    print("\nTruth:")
    for t in truth:
        print(f"  {t['voice']} {t['start_ms']:>6}-{t['end_ms']:<6} {t['text']}")
    print("App turns:")
    for t in bench["turns"]:
        print(f"  {t['voice']} {t['start_ms']:>6}-{t['end_ms']:<6} {t['text']}")


def check(truth_json, bench_json):
    truth = read_json(truth_json)
    lines = [l for l in Path(bench_json).read_text(encoding="utf-8-sig").splitlines() if l.strip()]
    bench = json.loads(lines[-1])
    problems = []

    if bench["voices"] != 2:
        problems.append(f"expected 2 voices, the app found {bench['voices']}")
    if any(not t["text"].strip() for t in bench["turns"]):
        problems.append("a turn has no text")

    # Map each truth voice to the app voice that covers most of its time.
    totals = {}
    for t in truth:
        for v, ms in time_by_voice(t, bench["turns"]).items():
            totals.setdefault(t["voice"], {}).setdefault(v, 0)
            totals[t["voice"]][v] += ms
    mapping = {who: max(by, key=by.get) for who, by in totals.items() if by}
    if set(mapping) != {"A", "B"}:
        problems.append(f"a truth voice has no app turns at all: {mapping}")
    elif mapping["A"] == mapping["B"]:
        problems.append(f"both people map to the same app voice ({mapping['A']})")

    right_turns = 0
    right_ms = 0
    speech_ms = 0
    for t in truth:
        by = time_by_voice(t, bench["turns"])
        want = mapping.get(t["voice"])
        speech_ms += t["end_ms"] - t["start_ms"]
        right_ms += by.get(want, 0)
        if by and max(by, key=by.get) == want:
            right_turns += 1
    share = right_ms / speech_ms if speech_ms else 0.0
    need_turns = len(truth) - 1
    if right_turns < need_turns:
        problems.append(f"{right_turns} of {len(truth)} turns on the right voice (need {need_turns})")
    if share < 0.90:
        problems.append(f"{share:.1%} of speech time on the right voice (need 90%)")

    print(
        json.dumps(
            {
                "voices": bench["voices"],
                "mapping": mapping,
                "turns_right": right_turns,
                "speech_time_right": round(share, 3),
                "audio_s": bench["audio_s"],
                "transcribe_s": round(bench["transcribe_s"], 2),
                "separate_s": round(bench["separate_s"], 2),
            }
        )
    )
    if problems:
        side_by_side(truth, bench)
        raise SystemExit("two-voice test failed: " + "; ".join(problems))
    print("two-voice test passed")


def main():
    if len(sys.argv) == 5 and sys.argv[1] == "join":
        join(*sys.argv[2:])
    elif len(sys.argv) == 4 and sys.argv[1] == "check":
        check(*sys.argv[2:])
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
