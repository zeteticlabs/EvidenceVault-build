"""Two-voice test for recorded conversations (docs/RECORDINGS.md section 9), Windows CI only.

Commands:

  python recordings_ci.py join <turns.json> <out.wav> <truth.json> [gap_ms] [repeat]
      Joins the per-turn 16 kHz mono 16-bit WAVs written by the text-to-speech step, with
      gap_ms (default 700) of silence between turns, the whole conversation `repeat` times
      (default 1; the long-recording run uses 60 for about an hour), and writes the truth:
      [{voice: "A"|"B", start_ms, end_ms, text}].

  python recordings_ci.py report <name> <truth.json> <recording-bench.json> <out.json> [run.json]
      The same measures as `check`, written to <out.json> without failing: a known limit
      recorded in bench.json (quick turn changes, two voices of the same gender). With
      run.json from the long run ({wall_s, peak_mb}) it adds them and FAILS when the peak
      memory is over PEAK_MB_BUDGET (the app must fit on a 16 GB laptop).

  python recordings_ci.py merge <bench.json> <result.json>...
      Adds the reports to bench.json under "recordings_known_limits".

  python recordings_ci.py check <truth.json> <recording-bench.json>
      Reads recording_bench's JSON line and asserts: two voices; each truth voice maps (by
      most time covered) to a different app voice; at least 7 of 8 truth turns have their
      majority time on the right voice; at least 90% of truth speech time is on the right
      voice; every turn's text is non-empty. On failure it prints truth and turns side by side.

Everything spoken is fictional (Alex Example and Jordan Sample).
"""

import json
import os
import sys
import wave
from pathlib import Path

RATE = 16_000
GAP_MS = 700
# Peak memory budget of one recording's listening and voice separation (a 16 GB laptop).
PEAK_MB_BUDGET = 6144


def read_json(path):
    # PowerShell may write a byte-order mark.
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def join(turns_json, out_wav, truth_json, gap_ms=GAP_MS, repeat=1):
    turns = read_json(turns_json)
    if isinstance(turns, dict):
        turns = [turns]
    gap_ms, repeat = int(gap_ms), int(repeat)
    silence = b"\x00\x00" * (RATE * gap_ms // 1000)
    datas = []
    for t in turns:
        with wave.open(t["wav"], "rb") as w:
            if (w.getframerate(), w.getnchannels(), w.getsampwidth()) != (RATE, 1, 2):
                raise SystemExit(f"{t['wav']}: expected 16 kHz mono 16-bit")
            datas.append(w.readframes(w.getnframes()))
    frames = bytearray()
    truth = []
    for r in range(repeat):
        for i, t in enumerate(turns):
            if frames:
                frames += silence
            start_ms = len(frames) // 2 * 1000 // RATE
            frames += datas[i]
            end_ms = len(frames) // 2 * 1000 // RATE
            seconds = (end_ms - start_ms) / 1000
            if r == 0:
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


def measure(truth, bench):
    """(summary dict, problems) for one recording_bench run against its truth."""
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
    need_turns = len(truth) - max(1, len(truth) // 8)
    if right_turns < need_turns:
        problems.append(f"{right_turns} of {len(truth)} turns on the right voice (need {need_turns})")
    if share < 0.90:
        problems.append(f"{share:.1%} of speech time on the right voice (need 90%)")
    minutes = bench["audio_s"] / 60 if bench["audio_s"] else 1.0
    summary = {
        "voices": bench["voices"],
        "mapping": mapping,
        "turns": len(truth),
        "turns_right": right_turns,
        "speech_time_right": round(share, 3),
        "audio_s": bench["audio_s"],
        "transcribe_s": round(bench["transcribe_s"], 2),
        "separate_s": round(bench["separate_s"], 2),
        "s_per_transcribe_minute": round(bench["transcribe_s"] / minutes, 2),
        "s_per_separate_minute": round(bench["separate_s"] / minutes, 2),
    }
    return summary, problems


def read_bench(bench_json):
    lines = [l for l in Path(bench_json).read_text(encoding="utf-8-sig").splitlines() if l.strip()]
    return json.loads(lines[-1])


def check(truth_json, bench_json):
    truth = read_json(truth_json)
    bench = read_bench(bench_json)
    summary, problems = measure(truth, bench)
    print(json.dumps(summary))
    if problems:
        side_by_side(truth, bench)
        raise SystemExit("two-voice test failed: " + "; ".join(problems))
    print("two-voice test passed")


def report(name, truth_json, bench_json, out_json, run_json=None):
    truth = read_json(truth_json)
    bench = read_bench(bench_json)
    summary, problems = measure(truth, bench)
    summary = {"name": name, **summary, "passes_two_voice_bar": not problems, "problems": problems}
    over = None
    if run_json:
        run = read_json(run_json)
        summary["wall_s"] = run.get("wall_s")
        summary["peak_mb"] = run.get("peak_mb")
        summary["peak_mb_budget"] = PEAK_MB_BUDGET
        if (run.get("peak_mb") or 0) > PEAK_MB_BUDGET:
            over = f"peak memory {run['peak_mb']} MB is over the {PEAK_MB_BUDGET} MB budget"
    Path(out_json).write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary, indent=2))
    summary_file = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_file:
        with open(summary_file, "a", encoding="utf-8") as f:
            f.write(f"\n### Recordings: {name}\n\n```json\n{json.dumps(summary, indent=2)}\n```\n")
    if problems:
        side_by_side(truth[:16], {"turns": bench["turns"][:24]})
        print(f"known limit recorded: {'; '.join(problems)}")
    if over:
        raise SystemExit(over)


def merge(bench_json, *results):
    data = json.loads(Path(bench_json).read_text(encoding="utf-8-sig"))
    data["recordings_known_limits"] = [read_json(r) for r in results if Path(r).exists()]
    Path(bench_json).write_text(json.dumps(data, indent=2), encoding="utf-8")
    print(json.dumps(data["recordings_known_limits"], indent=2))


def main():
    if len(sys.argv) in (5, 6, 7) and sys.argv[1] == "join":
        join(*sys.argv[2:])
    elif len(sys.argv) == 4 and sys.argv[1] == "check":
        check(*sys.argv[2:])
    elif len(sys.argv) in (6, 7) and sys.argv[1] == "report":
        report(*sys.argv[2:])
    elif len(sys.argv) >= 4 and sys.argv[1] == "merge":
        merge(*sys.argv[2:])
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
