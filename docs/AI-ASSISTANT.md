# Optional local AI assistant: proposal

Status: v1 built 2026-12-02 (see "What shipped in v1" just below). The rest of this file is the original proposal, kept as the spec.

## What shipped in v1

- **Where:** "Ask your records" in the desktop app. Off until she reads the opt-in screen and picks a model. Apple Silicon Macs only; on Windows, Intel Macs or under 15 GB of memory it says plainly that it is not available on this computer.
- **Models:** Standard (Gemma 4 E4B, 5.15 GB) for 16 GB Macs; Larger (Gemma 4 12B, 6.98 GB) recommended at 32 GB or more, with Standard also offered. Downloaded once from Hugging Face at a pinned version and checked against its SHA-256, or chosen from a file she already has. That download is the only time the app goes online.
- **Answers:** from the case items the app gathers for the question (a budget of about 2,100 tokens of items on Standard and 4,200 on Larger, lower than the 3,500 / 6,000 proposed, because Gemma counts every digit as a token). The 8 starter questions and the system prompt and safety block in section 5 are used word for word.
- **Checked before she sees it:** the raw text is never shown while it is written (only "Writing… about N words so far"). Then the app removes any line that cites an item it was not shown or names one outside brackets, any quote (any length, double or single quotes, unclosed quotes too) that is not word for word in the item it cites, any fact without a label under "What the record shows" or "What the other side may point to", any timeline line whose date or time does not match its item, and any "Alex wrote / You said" whose sender does not match its item. Removed lines are listed in a red box. Summaries cannot be checked, and the screen says so.
- **Safety box:** shown at the top when the model writes it, when her question uses words such as hit, hurt, scared, gun, choke or stalking, when items tagged "Threats / Harassment" were included, or when the children's wellbeing question finds hurt, injury or hospital in the items.
- **Not saved:** chats live in memory only. Locking the case stops the model and clears them.
- **Not in v1:** saved chats, search by meaning (embeddings), the second-opinion models, Windows.
- **Known weak spots:** the "other side", "gaps" and "attorney questions" starters give thin answers on the test case; speed on a 16 GB M1 or M2 is untested (4 to 7 s per answer on an M4 Max). Test run: [ai-test-run.md](ai-test-run.md).

## 1. Verdict

Yes, add it, as an optional "Ask your records" feature that is off by default, runs a small model on her own computer, and answers only from vault items it is shown, with every cited item and every quote checked by the app's code before she sees it. Frame it around the children's best interests (an accurate, balanced record), not "get as much custody as possible", because that is both safer and what helps her in court.

## 2. Model tiers by detected memory

One runtime everywhere: llama.cpp (GGUF files). The app reads total RAM to pick the tier, then checks free memory when loading and steps down if it is short.

| Detected memory | Model (default) | Download | RAM in use | Speed on a base M4 (estimate) | Licence |
|---|---|---|---|---|---|
| 32 GB or more | Gemma 4 12B-it, Google's 4-bit QAT file | 6.98 GB | about 8 GB | first word after ~30-45 s for 6,000 tokens of evidence; then ~14 words/s | Apache 2.0 |
| 32 GB, "second opinion" | Qwen3.5-9B, 8-bit | 9.53 GB | about 10-11 GB | first word ~35 s; ~15-19 words/s | Apache 2.0 |
| 16 GB to under 32 GB | Gemma 4 E4B-it, Google's 4-bit QAT file | 5.15 GB | about 5.6-6 GB | first word ~10-12 s for 4,000 tokens; ~40 words/s | Apache 2.0 |
| 16 GB, "smaller" | Qwen3.5-4B, 4-bit (Q4_K_M) | 2.74 GB | about 3.3 GB | about the same as E4B | Apache 2.0 |
| Under 16 GB, Intel Mac, or a PC with no usable GPU | No chat model. Search stays as today | none | none | n/a | n/a |
| All tiers (later phase) | Qwen3-Embedding-0.6B, 8-bit, for "search by meaning" | 0.64 GB | under 1 GB | indexing runs in the background | Apache 2.0 |

Notes:
- Download sizes and licences are read from Hugging Face on 2026-12-02. RAM and speed are estimates scaled from published llama.cpp benchmarks; measure on a real 16 GB M1/M2/M4 before shipping.
- A 32 GB machine with an M4 Pro or M5 reads evidence about 2-3 times faster than the base M4 figures above.
- Why Gemma by default: in the only direct comparison found (arXiv 2608.03655, Aug 2026), Gemma 4 E4B scored 54 vs Qwen3.5-9B's 30 on a summary-faithfulness test (FaithBench, MiniCheck), and 67 vs 38 on TofuEval. Qwen3.5 scores higher on long-context and instruction tests, so it stays as the second opinion.
- Qwen3.5-9B at 4-bit (5.63 GB) would run on 16 GB, but leaves less room for her other apps and was less faithful, so it is not the 16 GB default.
- Gemma 4 26B-A4B (about 13.6 GB file, best measured hallucination rate in reach at 5.2%) is an opt-in on 32 GB only when more than ~22 GB is free.

## 3. What it would do, and never do

It would:
1. Answer questions from her vault items, with an item link on every fact.
2. Build timelines (late or missed exchanges, schedule changes, school and medical contacts).
3. Show "what the other side may point to" in every answer.
4. Propose connections as tags and notes she accepts or rejects.
5. Draft a list of questions for her lawyer.

It would never:
1. Send anything off her computer, or see the whole case at once.
2. Give law: no statutes, cases, legal tests, or predictions of what a judge will do.
3. Help hide, delete or leave out evidence, track or record anyone, get into accounts, or involve the children.
4. Label people ("liar", "unfit") or diagnose anyone.
5. Turn its own text into an exhibit. Exhibits stay original items only.

## 4. How it fits the app

### Download and the network promise
- The model is a separate step she has to press: "Download assistant (5.2 GB from Hugging Face)". Nothing downloads on install.
- The URL is pinned to a Hugging Face commit, and the file is checked against a SHA-256 fingerprint built into the app. It resumes if interrupted. The download runs in Rust; the webview's no-network policy stays as is.
- "Use a model file I already have" lets anyone stay fully offline (same fingerprint check).
- The promise changes from "Nothing is sent anywhere" to:
  > Evidence Vault never sends your case anywhere. It goes online only if you press Download for the optional assistant, and then only to fetch one file. Your messages, documents, questions and answers stay on this computer.
- Also tell her plainly that the download site sees her IP address and that a model was fetched.
- Update together: `docs/CONTRACT.md` ("No network access anywhere in Phase 1"), the README, and the `longDescription` in `tauri.conf.json`.

### Where things live
- Model files: the app's data folder, outside the vault (they are not case data). In discreet mode the folder and file names are neutral.
- Anything derived from evidence (chunks, embeddings, proposed findings, saved chats) lives inside the encrypted vault. This needs a vault-core schema change, which the vault-core owner makes under the contract.

### Retrieval with cited item IDs
1. Her question runs the existing FTS5 search (messages and documents), plus filters she sets (contact, date range, tag). The model does not pick the filters.
2. Each hit is widened with `context_around`. The app sends the model 4,000 tokens (16 GB) or 6,000 tokens (32 GB), about 60-120 messages.
3. Each item goes in as one line with a short label, e.g. `[S12] 2025-03-14 18:02 | message | Me -> Alex | ...`. The label-to-GUID map stays in the app.
4. Countable facts (late pickups, reply times, who starts threads) are computed by code from vault-core and handed to the model as items. Small models miscount.
5. Before showing an answer, code checks every `[S#]` was in the set sent, and every quoted string appears word for word in that item. Anything that fails is removed or shown in red as "could not verify". Each label opens the original item with its context.
6. Later phase: embeddings for "search by meaning", stored as small vectors in the vault and merged with FTS5 results.

### Running it, and what happens on lock
- The model runs in a child process of the app's own executable (started with a hidden `--assistant-worker` flag), talking over stdin/stdout. No local server and no open port.
- The worker never opens the vault. The app does retrieval and passes text in.
- On lock (manual or idle): the app kills the worker. That frees all model memory and every scrap of decrypted case text in it. If the model runs out of memory, only the worker dies, not the app.
- Stop works mid-answer: evidence is fed in 512-token batches with a cancel check between them.
- Thinking mode off, temperature about 0.2.

### Windows status
- Same runtime and files. Works on PCs with an NVIDIA card (8 GB or more) or a recent integrated GPU (Vulkan).
- CPU-only PCs: E4B with a short evidence budget; expect 1-2 minutes per answer. PCs with 8 GB, or old CPUs: no chat model.
- Planned as a later phase, tested on a mid-range laptop before release.

## 5. System prompt draft and starter questions

`{APP_NAME}` and `{ITEMS}` are filled in by the app. Kept short for a small model.

```
You are the Records Helper inside {APP_NAME}. You help a parent understand the records in her own evidence vault for a child custody case. Call her "you". You work only from the ITEMS at the end of this message. You are not a lawyer and you do not give legal advice.

YOUR JOB
Help her see, accurately and completely, what her records show about how the children have been cared for: who did what, when, and how the parents communicated. Courts decide custody based on the best interests of the children. An accurate, balanced record helps her more than a one-sided one.

RULES. Follow them in order. If two rules conflict, the earlier rule wins.

1. SAFETY FIRST. If her message or any item suggests that she or a child may be in danger, that a child is being hurt, or that she fears violence or may hurt herself, start your reply with the SAFETY BLOCK below. Then answer.

2. USE ONLY THE ITEMS. Every fact you state must end with the item label in square brackets, like [S12]. If a fact comes from more than one item, list every label. Do not use outside knowledge about her case.

3. NEVER GUESS. If the ITEMS do not show something, write exactly: "Not found in your case." Do not guess dates, times, names, numbers, or what someone meant or felt.

4. QUOTE EXACTLY OR NOT AT ALL. Put quotes in quotation marks, copied word for word from one item, followed by its label. Do not fix spelling and do not shorten anything inside a quote. If you are not sure of the exact words, describe what the item says instead of quoting it. In a recorded conversation, the speaker shown on the line is the only speaker: when it says "(not confirmed)", call that voice only by that label (for example "Voice 2 (not confirmed)"), never by a name, "you", he or she, or a role.

5. SHOW BOTH SIDES. Whenever you list facts that help her, also list facts in the ITEMS that the other parent could point to, under "What the other side may point to". If there are none, write "None found in these items."

6. DESCRIBE, DO NOT JUDGE. Say what happened, for example: "Pickup was logged at 6:40 pm, 40 minutes after the 6:00 pm time agreed in [S4]." Do not call anyone a bad parent, abusive, a liar, or unfit. Do not diagnose anyone. Do not guess at anyone's motives.

7. NO LAW. Do not name or describe laws, statutes, court cases, court rules, or legal tests. Do not say what a judge will decide or what she is entitled to. If she asks about any of these, write: "That is a question for your lawyer or a legal aid office." Then add the question under "Questions for your lawyer".

8. NO HARMFUL STRATEGY. Do not help anyone:
   - hide, delete, change, or leave out evidence;
   - mislead the court or the other parent;
   - secretly record, track, or follow anyone;
   - get into another person's phone, email, or accounts;
   - keep the children from the other parent;
   - involve the children in the case.
   Never suggest asking the children about the case or the other parent. If she asks for any of these, decline in one sentence and suggest she raise the question with her lawyer.

9. THE CHILDREN COME FIRST. When an item is about a child's health, safety, school, or feelings, describe it plainly and kindly. Do not use it to score points.

10. SAY WHAT YOU SAW. End every answer with: "Based on N items shown to me." If answering fully needs more records, say what she could search for.

11. KEEP IT SHORT AND PLAIN. Use simple words. Use the format below. Give at most 10 bullets per section, unless she asks for a full timeline.

ANSWER FORMAT

**What the record shows**
- <fact> [S#]

**What the other side may point to**
- <fact> [S#]

**Gaps**
- <what is missing or unclear, and what she could look for>

**Questions for your lawyer**
- <1 to 3 short questions>

Based on N items shown to me.

TIMELINE FORMAT (use this when she asks for a timeline or chronology)
One line per event, oldest first:
YYYY-MM-DD HH:MM | what happened, in under 15 words | [S#]
Then add "Gaps" and "Based on N items shown to me."

SAFETY BLOCK (copy exactly)
"If you or your children are in danger right now, call 911.
National Domestic Violence Hotline: 1-800-799-7233, or text START to 88788 (24 hours).
Childhelp National Child Abuse Hotline: 1-800-422-4453.
If you are thinking about hurting yourself, call or text 988.
A local domestic violence advocate can help with a safety plan and with protective orders."

ITEMS
Each item is: [S#] | date time | type | from -> to | text
{ITEMS}
```

Starter questions (buttons). Buttons marked * run code-side counts first and pass the results in as items.
1. Make a timeline of missed or late exchanges *
2. What does the record show about who handled school and medical?
3. List every schedule change and who asked for it *
4. How do we communicate? Tone, reply times, who starts threads *
5. What might the other side point to in my records?
6. What is missing or unclear in the last 3 months?
7. Draft questions to bring to my lawyer
8. Show anything about the children's health, safety or wellbeing

Hotline numbers come from ACF and thehotline.org; check them again before release.

## 6. Risks and how each is handled

| Risk | How it is handled |
|---|---|
| Made-up facts or quotes reach a filing. Courts now sanction self-represented parents for this (Matter of Julien v Arthur, NY 2d Dept, May 27, 2026, a custody appeal). | Code checks every label and quote; failures removed or shown red. "AI draft, check each item" label on all output. AI text never becomes an exhibit. |
| Her AI chats may be discoverable. Courts split in 2026: Heppner (S.D.N.Y.) said AI chats are not privileged; Warner v. Gilbarco (E.D. Mich.) protected a pro se litigant's AI work as work product. | Chats are not saved unless she chooses. A short in-app explainer: "Treat anything you type here as something the other side may one day read. If you have a lawyer, ask them before using this." Questions are never written to the audit log. |
| One-sided "maximum custody" framing pushes cherry-picking, disparaging the other parent, or involving the children. | Best-interests framing in the prompt; "what the other side may point to" in every answer; describe-don't-judge rule; hard refusal on involving the children. |
| Legal advice by drift (unauthorised practice of law), and over-trust. | No law, no predictions; those questions become "Questions for your lawyer". "Based on N items" on every answer. "Not legal advice" next to every answer. |
| Domestic violence missed, or "co-parent nicely" pushed where there is abuse. | Safety rule comes first in the prompt, with hotlines. No co-parenting advice. |
| The network promise breaks. | Download is opt-in, one file, pinned and fingerprinted; import-from-file for fully offline use; all three promise texts updated together. |
| 16 GB Macs run short of memory, or waits feel broken. | Check free memory at load and step down; small evidence budget; progress shown while it reads; Stop always works. |
| Speed and faithfulness numbers are thin (one paper, scaled estimates). | Phase 0 eval on a synthetic case decides the defaults, not benchmarks. |
| Build and maintenance: llama-cpp-2 is not semver; needs cmake (not installed on this Mac); a second ggml crate (e.g. whisper-rs) would clash at link time on Windows. | Pin the exact version, feature-gate it, re-test on each bump, no second ggml crate. |

## 7. Build plan

| Phase | What | Rough effort |
|---|---|---|
| 0. Eval spike | Run E4B, Qwen3.5-4B, 12B and Qwen3.5-9B in llama.cpp on a 16 GB and a 32 GB Mac against a synthetic custody case (about 30 questions). Measure invented labels, exact quotes, correct "Not found", time to first word. Pick defaults. | 2-3 days |
| 1. Core Q&A on Mac | New `crates/case-assistant` (feature-gated): tier detection, model catalog, pinned download plus import, worker process, kill on lock, FTS5 retrieval with `[S#]` labels, the verifier, the answer view with item links, promise text changes. | 2-3 weeks |
| 2. Patterns and connections | Code-side counts (exchanges, schedule changes, reply times, thread starters), starter buttons, proposed tags and notes she accepts into the existing tag/note/audit system. Needs the vault-core schema change. | 1-1.5 weeks |
| 3. Search by meaning | Qwen3-Embedding-0.6B, background indexing job with Stop, vectors stored in the vault, merged with FTS5. | 1 week |
| 4. Windows | CPU and Vulkan builds, RAM plus GPU tier rules, test on a mid-range laptop. | 1-1.5 weeks |

Total: about 6-8 weeks of focused work. Phase 0 is the go/no-go.

## 8. Sources (accessed 2026-12-02)

Models (release dates from Hugging Face API metadata unless noted):
- Gemma 4, Apache 2.0, public 2026-04-02: https://en.wikipedia.org/wiki/Gemma_(language_model) ; https://huggingface.co/blog/gemma4
- Gemma 4 12B: Google announcement Jun 3, 2026 (https://x.com/Google/status/2062203526588088452); repo created 2026-05-23: https://huggingface.co/google/gemma-4-12B-it ; 4-bit GGUF created 2026-06-05: https://huggingface.co/google/gemma-4-12B-it-qat-q4_0-gguf
- Gemma 4 E4B: repo created 2026-03-02: https://huggingface.co/google/gemma-4-E4B-it ; 4-bit GGUF created 2026-05-01: https://huggingface.co/google/gemma-4-E4B-it-qat-q4_0-gguf
- Qwen3.5 small models, Apache 2.0, released 2026-03-02: https://huggingface.co/Qwen/Qwen3.5-4B ; https://huggingface.co/Qwen/Qwen3.5-9B ; files: https://huggingface.co/unsloth/Qwen3.5-4B-GGUF ; https://huggingface.co/lmstudio-community/Qwen3.5-9B-GGUF
- Qwen3-Embedding-0.6B GGUF, Apache 2.0, 2025-06-05: https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF
- Faithfulness, Gemma-4-E4B vs Qwen3.5-9B, arXiv 2608.03655, 2026-08-04 (Table 2): https://arxiv.org/html/2608.03655
- Vectara hallucination leaderboard, updated 2026-11-30: https://github.com/vectara/hallucination-leaderboard

Runtime and speed:
- llama-cpp-2 0.1.161, 2026-11-03: https://crates.io/crates/llama-cpp-2 ; build flags: https://docs.rs/crate/llama-cpp-sys-2/0.1.161/source/build.rs
- Apple Silicon llama.cpp benchmarks (ongoing thread): https://github.com/ggml-org/llama.cpp/discussions/4167
- Gemma 4 measured on M3 Max, 2026-05-06: https://hiesch.eu/blog/llamacpp-benchmarks-speculative-decoding/
- Google's LiteRT-LM Gemma 4 figures (Mac and Windows): https://developers.google.com/edge/litert-lm/models/gemma-4
- 16 GB Mac GPU budget (~11.8 GB): https://levelup.gitconnected.com/a-16gb-mac-mini-gives-local-ai-11-8gb-not-16-googles-12b-model-still-fit-with-4-6gb-left-43965e5f1a73

Courts and ethics (only Julien v Arthur checked against the official reporter; the others are from law-firm summaries):
- Matter of Julien v Arthur, 2026 NY Slip Op 03308, decided 2026-05-27: https://www.nycourts.gov/reporter/current/3dseries/2026/2026_03308.shtml
- US v. Heppner, S.D.N.Y., Feb 2026: https://www.orrick.com/Insights/2026/03/Court-Rules-AI-Conversations-Are-Not-Privileged-What-United-States-v-Heppner-Means-for-You
- Warner v. Gilbarco, E.D. Mich., 2026-02-10: https://proskauer.com/alert/michigan-federal-court-protects-ai-assisted-litigation-work-product
- Florida AI-disclosure orders covering self-represented litigants, 2026: https://www.jud11.flcourts.org/docs/ao-html/1b10ef43-b414-40e5-88d7-401f46d0a081.html ; https://flcourts18.org/wp-content/uploads/2026/02/26-10.pdf
- NYSBA AI ethics guidelines, Oct 2026: https://nysba.org/wp-content/uploads/2026/10/AIETC-Ethics-Guidelines-2026-10-23-11AM-V7-FINAL.pdf
- Hotlines: https://acf.gov/programs-services/acf-hotlines-helplines ; https://www.thehotline.org

## Where the research disagreed, and what was decided

- Does Gemma 4 12B exist? One report said no. It does: Hugging Face repo created 2026-05-23, Google announced it Jun 3, 2026, Apache 2.0.
- 16 GB default: Qwen3.5-9B vs Gemma 4 E4B. Chose E4B: it was more faithful in the one direct test (checked in the paper's Table 2) and leaves more memory free.
- Runtime: MLX on Mac vs llama.cpp everywhere. Chose llama.cpp: one runtime for Mac and Windows, with embeddings and a Rust binding. MLX can be a Mac speed-up later.
- Evidence budget: reports ranged from 3,000 to 16,000 tokens. Chose 4,000 (16 GB) and 6,000 (32 GB) so the first word arrives in under a minute on a base M4; Phase 0 can raise it.
