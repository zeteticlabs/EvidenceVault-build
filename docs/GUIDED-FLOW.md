# Guided flow: rules for every screen

Who uses this: one person, not technical, under stress, on a Windows laptop. She must always know three things:
what she is doing now, what the app is doing now, and what comes next. If a screen can't answer all three at a glance, it isn't finished.

## 1. One path, always visible

The sidebar shows the whole path as numbered steps, with a check on each finished step and "You are here" on the current one:

1. **Bring in your messages:** phone backup (iMessage, WhatsApp, voice notes).
2. **Add your documents:** optional, and it says so.
3. **Prepare my case overnight:** one button.
4. **Read your morning review:** answers, patterns, timeline.
5. **Make an exhibit:** files for your lawyer or the court.

Timeline, Ask and Settings sit below the path as tools, not as steps. Case home always shows one big "Next" button for the next unfinished step.

## 2. Every screen

- **The title** says the action in her words ("Bring in your messages"), not the feature name.
- **One sentence** says why she is doing it.
- **One primary button.** Everything else is secondary or behind "More options".
- **Back is always there.** Leaving a screen never loses work.
- **No jargon on the main path.** Use her words, not ours:

  | Not this | This |
  |---|---|
  | ingest | bring in |
  | SHA-256 / hash | fingerprint |
  | Bates | page numbers the court uses |
  | vault | your case file |
  | OCR | reading text from pictures |
  | model | AI helper |

  Technical detail can live in a "How this works" fold.

## 3. Before anything long starts

One card that answers each of these:
- **What it will do:** for example, "Read 8,900 messages and 41 voice notes".
- **How long:** as a range for HER laptop (from the speed test), never a best case.
- **What she needs:** plugged in, lid open, don't shut down. Each one is a checkbox the app ticks itself when it can tell.
- **What it will not do:** nothing leaves this computer; nothing is changed or deleted.

## 4. While it runs, never a bare spinner

- **One line saying what is happening, in plain words:** "Reading WhatsApp messages from March 2024: 1,240 of 8,900".
- **A step list:** done ✓, now ●, later ○, with a time range left.
- **What she can do meanwhile:** "You can leave this running and go to bed."
- **Pause and Resume.** After a restart, it says where it stopped and continues from there.

## 5. When it ends

- **What changed,** with counts.
- **Anything that needs her,** by name. For example: "3 voice notes couldn't be read: listen to them here".
- **The one next step.**

## 6. When something goes wrong

Three lines: what happened, whether her files are safe (they always are; say so), and one button that fixes it or retries. Error codes stay in "Details".

## 7. The morning review, including Patterns

- **It opens on a short summary:** what was found, then what to look at first.
- **Each section folds.** No more than about 5 items show before "Show more".
- **Patterns:**
  - It is introduced in one gentle sentence: these describe what the messages say; deciding what they mean is for the court.
  - Each item shows its quote, its date and who sent it, with two buttons: "Keep this" and "Not relevant".
  - Nothing becomes a tag until she says so.
  - Her own messages are included, labelled kindly: "Your lawyer should see these too."
- **The safety block** appears whenever a danger cue does, never hidden in a fold.

## 8. Feel (apple-design)

- Buttons answer on press. Use critically damped springs, with no bounce on menus or panels.
- A panel leaves the way it came in.
- `prefers-reduced-motion` gives cross-fades. 200% text keeps working.
- Calm, not busy:
  - one accent colour
  - progress moves smoothly, never jumps backwards
  - no confetti; the completion state is a quiet check and a sentence

## 9. How we check it

- **A fresh-eyes walkthrough** by someone, or an agent, playing her: someone who has never seen the app. They go from install to exhibit and note every moment they wonder "what now?" or "what is it doing?". Each one is a bug.
- **The screens to cover:** 200% zoom, the Windows default font, and 1366×768 (her screen size class).
