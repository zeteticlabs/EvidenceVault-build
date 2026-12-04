// Drives headless Chrome over the DevTools protocol against the mock (npm run dev must be
// running) and saves every screen in every look to docs/screens/phase2/<look>-<screen>.png.
// Usage: node scripts/screenshots.ts [baseUrl] [ask|whatsapp]  ("ask" takes only the Ask your records
// shots; "whatsapp" only the Sky WhatsApp shots, sky-4g-... and sky-4h-...; "final" the guided path and
// overnight screens at 1366x768 and 200% zoom, saved to docs/screens/final/; "recordings" the
// recorded-conversation screens, at most 8, saved to docs/screens/recordings/; "people" the three
// "A person in the case..." shots at 1366x768, saved to $SHOTS_OUT or docs/screens/people/)
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const BASE = process.argv[2] ?? "http://127.0.0.1:5174/";
const ONLY_FINAL = process.argv[3] === "final";
const ONLY_RECORDINGS = process.argv[3] === "recordings";
const ONLY_PEOPLE = process.argv[3] === "people";
const OUT = ONLY_PEOPLE
  ? resolve(process.env.SHOTS_OUT ?? resolve(import.meta.dirname, "../../../../docs/screens/people"))
  : resolve(import.meta.dirname, `../../../../docs/screens/${ONLY_FINAL ? "final" : ONLY_RECORDINGS ? "recordings" : "phase2"}`);
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = Number(process.env.CDP_PORT ?? 9333);
const ONLY_ASK = process.argv[3] === "ask";
const ONLY_WHATSAPP = process.argv[3] === "whatsapp";
mkdirSync(OUT, { recursive: true });

const chrome = spawn(
  CHROME,
  [
    "--headless=new",
    `--remote-debugging-port=${PORT}`,
    `--user-data-dir=${mkdtempSync(join(tmpdir(), "ev-shots-"))}`,
    "--hide-scrollbars",
    // The recordings shots play a clip so "Yes, that's you" can show (the mock's audio is silent).
    "--autoplay-policy=no-user-gesture-required",
    "--window-size=1280,820",
    "about:blank",
  ],
  { stdio: "ignore" },
);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function target(): Promise<string> {
  for (let i = 0; i < 50; i += 1) {
    try {
      const list = (await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json()) as Array<{ type: string; webSocketDebuggerUrl: string }>;
      const page = list.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch {
      /* not up yet */
    }
    await sleep(200);
  }
  throw new Error("Chrome did not start");
}

const ws = new WebSocket(await target());
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let id = 0;
const pending = new Map<number, (v: unknown) => void>();
ws.addEventListener("message", (e) => {
  const msg = JSON.parse(String(e.data)) as { id?: number; result?: unknown; error?: unknown };
  if (msg.id !== undefined) pending.get(msg.id)?.(msg.error ? { error: msg.error } : msg.result);
});
function send(method: string, params: Record<string, unknown> = {}): Promise<any> {
  const n = ++id;
  ws.send(JSON.stringify({ id: n, method, params }));
  return new Promise((r) => pending.set(n, r));
}
async function evaluate(expr: string): Promise<unknown> {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  return r?.result?.value;
}
/** Clicks the first visible button/label/summary whose text includes `text`. */
async function click(text: string): Promise<void> {
  const ok = await evaluate(`(() => {
    const els = [...document.querySelectorAll('button, label, summary, a')];
    const el = els.find((e) => e.textContent && e.textContent.includes(${JSON.stringify(text)}) && !e.disabled);
    if (!el) return false;
    el.click();
    return true;
  })()`);
  if (!ok) console.warn(`  (no clickable "${text}")`);
  await sleep(250);
}
async function type(selector: string, value: string): Promise<void> {
  await evaluate(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return false;
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  })()`);
  await sleep(150);
}
async function waitFor(text: string, ms = 15000): Promise<void> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await evaluate(`document.body.innerText.includes(${JSON.stringify(text)})`)) return;
    await sleep(200);
  }
  console.warn(`  (timed out waiting for "${text}")`);
}
async function open(screen: string, look: string, extra = ""): Promise<void> {
  await send("Page.navigate", { url: `${BASE}?screen=${screen}&look=${look}${extra}` });
  await sleep(900);
}
async function shot(name: string): Promise<void> {
  await sleep(300);
  const r = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(OUT, `${name}.png`), Buffer.from(r.data, "base64"));
  console.log(`saved ${name}.png`);
}

await send("Page.enable");
await send("Runtime.enable");
await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 820, deviceScaleFactor: 1, mobile: false });

if (ONLY_FINAL) {
  // Builder C's screens, Sky look, at her two likely windows: 1366x768, and the same screen at
  // 200% zoom (a 683x384 page drawn at twice the pixels).
  const sizes = [
    { tag: "1366", width: 1366, height: 768, scale: 1 },
    { tag: "200pct", width: 683, height: 384, scale: 2 },
  ];
  const scrollTo = (text: string) =>
    evaluate(`(() => {
      const el = [...document.querySelectorAll('h1, h2, h3, legend, button, p')].find((e) => e.textContent && e.textContent.includes(${JSON.stringify(text)}));
      el?.scrollIntoView({ block: 'start' });
      return !!el;
    })()`);
  for (const s of sizes) {
    await send("Emulation.setDeviceMetricsOverride", { width: s.width, height: s.height, deviceScaleFactor: s.scale, mobile: false });
    const name = (n: string) => `${s.tag}-${n}`;

    await open("home", "sky");
    await waitFor("Your steps");
    await shot(name("01-home"));

    await open("home", "sky", "&overnight=stopped");
    await waitFor("stopped at step");
    await shot(name("02-home-continue"));

    await open("overnight", "sky");
    await waitFor("How long on this computer");
    await shot(name("03-overnight-before"));
    await scrollTo("What it needs");
    await shot(name("03b-overnight-before-needs"));
    await click("start tonight");
    await click("Start tonight");
    await waitFor("left");
    await sleep(1200);
    await shot(name("04-overnight-running"));
    await click("Pause");
    await waitFor("Continue");
    await sleep(600);
    await shot(name("05-overnight-paused"));

    await open("review", "sky");
    await waitFor("Look at this first");
    await shot(name("06-review-summary"));
    await click("Patterns in the messages");
    await sleep(600);
    await scrollTo("Patterns in the messages");
    await shot(name("07-review-patterns"));
    await click("Keep this");
    await sleep(400);
    await shot(name("07b-review-pattern-kept"));

    await open("review", "sky", "&safety=on");
    await waitFor("Look at this first");
    await shot(name("08-review-safety"));

    await open("review", "sky");
    await waitFor("Look at this first");
    await click("More options");
    await click("Save a copy");
    await waitFor("not evidence");
    await shot(name("09-review-save-copy"));

    await open("review", "sky");
    await waitFor("Look at this first");
    await click("More options");
    await click("See the pattern counts");
    await waitFor("Late night here means");
    await shot(name("10-pattern-counts"));
    await scrollTo("Show every month");
    await shot(name("10b-pattern-counts-months"));

    await open("timeline", "sky", "&overnight=finished");
    await waitFor("items");
    await evaluate(`(() => {
      const el = [...document.querySelectorAll('.item')].find((e) => e.textContent.includes('what a voice note says'));
      el?.scrollIntoView({ block: 'center' });
      el?.click();
      return !!el;
    })()`);
    await sleep(900);
    await evaluate(`document.querySelector('.transcript')?.scrollIntoView({ block: 'center' })`);
    await shot(name("11-timeline-transcript"));

    await open("exhibit", "sky");
    await waitFor("Make an exhibit");
    await click("Continue");
    await sleep(400);
    await scrollTo("Also make");
    await shot(name("12-exhibit-options"));

    await open("settings", "sky");
    await waitFor("Transcribe voice notes");
    await scrollTo("Transcribe voice notes");
    await shot(name("13-settings-transcribe"));
    await click("Turn on");
    await waitFor("Download the speech files");
    await scrollTo("Transcribe voice notes");
    await shot(name("13b-settings-transcribe-download"));
  }
  ws.close();
  chrome.kill();
  process.exit(0);
}

if (ONLY_RECORDINGS) {
  // docs/RECORDINGS.md section 10: step 1, the add card's after state, Who is speaking?, the
  // recording page, Ask with a recording chip, exhibit options. Sky, 1366x768; the two densest
  // screens again at 200% zoom.
  const scrollTo = (text: string, block = "start") =>
    evaluate(`(() => {
      const el = [...document.querySelectorAll('h1, h2, h3, legend, button, p, summary, strong')].find((e) => e.textContent && e.textContent.includes(${JSON.stringify(text)}));
      el?.scrollIntoView({ block: ${JSON.stringify(block)} });
      return !!el;
    })()`);
  const size = async (w: number, h: number, scale: number) =>
    send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: scale, mobile: false });
  await size(1366, 768, 1);

  await open("import", "sky");
  await waitFor("Recordings of conversations");
  await scrollTo("Recordings of conversations", "start");
  await evaluate(`document.getElementById("main")?.scrollBy(0, -24)`);
  await shot("1366-01-step1-recordings");

  await click("Add recording files");
  await waitFor("Add 4 recordings");
  await click("Add 4 recordings");
  await waitFor("Your recordings are in", 20000);
  await scrollTo("Your recordings are in");
  await shot("1366-02-add-done-time-check");

  await open("recording", "sky", "&focus=rec-dentist");
  await waitFor("Who is speaking in");
  await click("Voice 1");
  await waitFor("Yes, that's you", 8000);
  await shot("1366-03-who-is-speaking");

  await open("recording", "sky", "&focus=rec-soccer");
  await waitFor("What was said");
  await shot("1366-04-recording-page");

  await open("ask", "sky", "&assistant=ready");
  await waitFor("Start with a question");
  await click("Make a timeline of missed");
  await waitFor("Recorded conversation,", 40000);
  await sleep(800);
  await evaluate(`[...document.querySelectorAll('.src-item')].find((e) => e.textContent.includes('Recorded conversation'))?.scrollIntoView({ block: 'center' })`);
  await shot("1366-05-ask-recording-chip");

  await open("exhibit", "sky");
  await waitFor("Make an exhibit");
  await scrollTo("Recordings", "start");
  await shot("1366-06-exhibit-recordings");

  await size(683, 384, 2);
  await open("recording", "sky", "&focus=rec-dentist");
  await waitFor("Who is speaking in");
  await scrollTo("Who is speaking in");
  await shot("200pct-03-who-is-speaking");

  await open("recording", "sky", "&focus=rec-soccer@64000");
  await waitFor("What was said");
  await sleep(600);
  await shot("200pct-04-recording-page");

  ws.close();
  chrome.kill();
  process.exit(0);
}

if (ONLY_PEOPLE) {
  // "Who is speaking?" in a case with no messages from the other parent (`people=none`):
  // the name field, the voice named, and someone already in the case offered back.
  await send("Emulation.setDeviceMetricsOverride", { width: 1366, height: 768, deviceScaleFactor: 1, mobile: false });
  const scrollTo = (text: string) =>
    evaluate(`(() => {
      const el = [...document.querySelectorAll('h1, h2, h3')].find((e) => e.textContent && e.textContent.includes(${JSON.stringify(text)}));
      el?.scrollIntoView({ block: 'start' });
      return !!el;
    })()`);
  await open("recording", "sky", "&focus=rec-dentist&people=none");
  await waitFor("Who is speaking in");
  await scrollTo("Who is speaking in");
  await click("A person in the case");
  await type(".voice-person input", "Jordan Sample");
  await shot("1366-people-01-name-field");

  await click("Add Jordan Sample");
  await waitFor("Fix the name", 8000);
  await scrollTo("Who is speaking in");
  await shot("1366-people-02-named");

  await click("No");
  await click("A person in the case");
  await type(".voice-person input", "jordan  sample");
  await shot("1366-people-03-already-in-case");

  ws.close();
  chrome.kill();
  process.exit(0);
}

if (ONLY_WHATSAPP) {
  // WhatsApp chats in a backup, next to the Messages ones.
  await open("import", "sky");
  await waitFor("My iPhone");
  await click("My iPhone");
  await click("This is a backup of my own iPhone");
  await click("Continue");
  await type("input[type=password]", "example-backup-pass");
  await click("Open backup");
  await waitFor("School run parents");
  await click("School run parents");
  await click("Alex Example");
  await shot("sky-4g-whatsapp-conversations");
  await click("WhatsApp (");
  await shot("sky-4g2-whatsapp-only");
  // A WhatsApp chat export: the weaker-evidence note and "Which name is you?".
  await open("import", "sky");
  await waitFor("Add a WhatsApp chat export");
  await evaluate(`document.getElementById('wa-export-h')?.scrollIntoView({ block: 'center' })`);
  await shot("sky-4h0-whatsapp-export-button");
  await click("Add a WhatsApp chat export");
  await waitFor("Which name is you?");
  await click("Sam Parent");
  await shot("sky-4h-whatsapp-export-name");
  await click("Bring in this chat");
  await waitFor("Your messages are in", 30000);
  await shot("sky-4h2-whatsapp-export-done");
  await click("See your timeline");
  await waitFor("items");
  // Only the WhatsApp people: the export's "Alex Example".
  await evaluate(`(() => {
    const sel = [...document.querySelectorAll('select')].find((x) => [...x.options].some((o) => o.value.startsWith('whatsapp')));
    if (!sel) return false;
    const opt = [...sel.options].find((o) => o.value.startsWith('whatsapp'));
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(sel, opt.value);
    sel.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  })()`);
  await sleep(1200);
  await shot("sky-4h3-timeline-with-whatsapp");
  ws.close();
  chrome.kill();
  process.exit(0);
}

for (const look of ["sky", "docket", "chambers", "plain"]) {
  await open("ask", look);
  await waitFor("Set up the assistant");
  await shot(`${look}-9a-ask-setup`);
  await click("Set up the assistant");
  await waitFor("Choose a model");
  await shot(`${look}-9a2-ask-choose`);
  await click("Download (");
  await sleep(3000);
  await shot(`${look}-9b-ask-download`);

  await open("ask", look, "&assistant=ready");
  await waitFor("Start with a question");
  await shot(`${look}-9c-ask-ready`);
  await click("Make a timeline of missed");
  await sleep(2500);
  await shot(`${look}-9c2-ask-writing`);
  await waitFor("Answers are not saved. Check every source", 30000);
  await evaluate(`document.querySelectorAll('.src-chip')[1]?.click()`);
  await evaluate(`document.querySelector('.ask-turn')?.scrollIntoView()`);
  await shot(`${look}-9d-ask-answer`);

  await open("ask", look, "&assistant=unavailable");
  await waitFor("isn't available");
  await shot(`${look}-9e-ask-unavailable`);

  await open("settings", look, "&assistant=ready");
  await waitFor("Turn off the assistant");
  await evaluate(`(() => { const m = document.getElementById('main'); const h = document.getElementById('assistant-h'); if (m && h) m.scrollTop = h.getBoundingClientRect().top - m.getBoundingClientRect().top + m.scrollTop - 24; window.scrollTo(0, 0); })()`);
  await shot(`${look}-8c-settings-assistant`);
  if (ONLY_ASK) {
    await open("first", look);
    await shot(`${look}-1-first-launch`);
    continue;
  }

  await open("first", look);
  await shot(`${look}-1-first-launch`);

  await open("open", look);
  await shot(`${look}-2-open-case`);
  await click("Start a new case");
  await type("input[type=text]", "Custody 2026");
  await click("Choose folder");
  await sleep(300);
  await evaluate(`(() => { const p = document.querySelectorAll('input[type=password]'); return p.length })()`);
  const pw = "maple river lantern quiet";
  await evaluate(`(() => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    for (const el of document.querySelectorAll('input[type=password]')) { set.call(el, ${JSON.stringify(pw)}); el.dispatchEvent(new Event('input', { bubbles: true })); }
  })()`);
  await shot(`${look}-2b-new-case`);

  await open("home", look);
  await waitFor("Where things stand");
  await shot(`${look}-3-case-home`);

  await open("import", look);
  await waitFor("My iPhone");
  await click("My iPhone");
  await click("This is a backup of my own iPhone");
  await shot(`${look}-4a-bring-in-source`);
  await click("Continue");
  await type("input[type=password]", "example-backup-pass");
  await shot(`${look}-4b-bring-in-password`);
  await click("Open backup");
  await waitFor("Alex Example");
  await click("Alex Example");
  await shot(`${look}-4c-bring-in-conversations`);
  await click("Bring in 1 conversation");
  await sleep(2600);
  await shot(`${look}-4d-bring-in-progress`);
  await waitFor("Your messages are in", 30000);
  await shot(`${look}-4e-bring-in-done`);

  await open("import", look, "&backups=blocked");
  await waitFor("Your Mac needs to allow this first");
  await shot(`${look}-4f-bring-in-backups-blocked`);

  await open("documents", look);
  await shot(`${look}-5a-add-documents`);
  await click("Choose files");
  await sleep(1300);
  await shot(`${look}-5b-add-documents-reading`);
  await waitFor("See them in the timeline", 15000);
  await shot(`${look}-5c-add-documents-done`);

  await open("timeline", look);
  await waitFor("items");
  await sleep(500);
  await shot(`${look}-6a-timeline`);
  await evaluate(`document.querySelectorAll('[role=option]')[3]?.click()`);
  await sleep(900);
  await shot(`${look}-6b-timeline-panel`);
  await evaluate(`(() => { const p = document.querySelector('.panel'); if (p) p.scrollTop = 99999; })()`);
  await shot(`${look}-6d-timeline-panel-tags`);
  await type("#tl-search", "pickup");
  await sleep(900);
  await shot(`${look}-6c-timeline-search`);

  await open("exhibit", look);
  await waitFor("Make an exhibit");
  await sleep(400);
  await shot(`${look}-7a-exhibit-what`);
  await click("Continue");
  await shot(`${look}-7b-exhibit-details`);
  await click("Check what will be included");
  await waitFor("ready to make");
  await shot(`${look}-7c-exhibit-check`);
  await click("Choose a folder and make it");
  await waitFor("is saved", 20000);
  await shot(`${look}-7d-exhibit-done`);

  await open("settings", look);
  await shot(`${look}-8a-settings`);
  await click("Delete this case");
  await shot(`${look}-8b-settings-delete`);
}

ws.close();
chrome.kill();
