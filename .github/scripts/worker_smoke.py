"""Smoke test of the assistant's model worker on Windows.

Runs `<exe> --assistant-worker <model.gguf>` exactly as the app does (a child process talking
JSON lines over stdin/stdout), asks one short question and checks that the model loads and
answers with at least one token. The tiny CI model is not Gemma 4, so the test-only switch
EVIDENCE_VAULT_WORKER_ANY_MODEL=1 lets the worker serve it.

Usage: python worker_smoke.py <exe> <model.gguf>
"""

import json
import os
import subprocess
import sys
import threading
import time

TIMEOUT_S = 600


def main() -> int:
    exe, model = sys.argv[1], sys.argv[2]
    env = dict(os.environ, EVIDENCE_VAULT_WORKER_ANY_MODEL="1")
    started = time.time()
    proc = subprocess.Popen(
        [exe, "--assistant-worker", model],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        env=env,
        text=True,
        encoding="utf-8",
    )
    timer = threading.Timer(TIMEOUT_S, proc.kill)
    timer.start()
    request = {
        "op": "generate",
        "system": "You answer in one short sentence.",
        "user": "What is the capital of France?",
        "max_tokens": 24,
        "temperature": 0.0,
        "n_ctx": 2048,
    }
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(json.dumps(request) + "\n")
    proc.stdin.flush()

    ready = None
    done = None
    tokens = []
    for line in proc.stdout:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if "ready" in msg:
            ready = msg
            print(f"model loaded in {msg.get('ms')} ms")
        elif "token" in msg:
            tokens.append(msg["token"])
        elif "done" in msg:
            done = msg
            break
        elif "error" in msg:
            print(f"worker error: {msg}")
            break
    proc.stdin.close()
    try:
        proc.wait(timeout=60)
    except subprocess.TimeoutExpired:
        proc.kill()
    timer.cancel()

    answer = "".join(tokens).strip()
    print(f"answer: {answer!r}")
    print(f"done: {done}")
    print(f"total {time.time() - started:.1f} s, worker exit code {proc.returncode}")
    if ready is None:
        print("FAIL: the model never loaded")
        return 1
    if done is None or done.get("tokens", 0) < 1 or not answer:
        print("FAIL: no answer")
        return 1
    if proc.returncode != 0:
        print("FAIL: the worker did not exit cleanly when its input closed")
        return 1
    print("OK: the worker loaded the model and answered")
    return 0


if __name__ == "__main__":
    sys.exit(main())
