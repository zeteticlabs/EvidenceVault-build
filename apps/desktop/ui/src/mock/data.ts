/**
 * Fictional sample data for the mock backend. Deterministic (seeded), so screenshots and tests
 * see the same case every time. Every name, number and address is made up (555-01xx numbers,
 * example.com addresses).
 */
import type {
  Attachment,
  Chat,
  DateSource,
  Document,
  DocumentKind,
  Handle,
  Message,
  Service,
  Tapback,
  TextMethod,
  ThreadSummary,
} from "../ipc-types.ts";

/** Small fast seeded PRNG (mulberry32). */
export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function pick<T>(r: () => number, list: readonly T[]): T {
  const v = list[Math.floor(r() * list.length)];
  if (v === undefined) throw new Error("pick from empty list");
  return v;
}

function uuid(r: () => number): string {
  const hex = () => Math.floor(r() * 16).toString(16).toUpperCase();
  const seg = (n: number) => Array.from({ length: n }, hex).join("");
  return `${seg(8)}-${seg(4)}-4${seg(3)}-A${seg(3)}-${seg(12)}`;
}

function sha(r: () => number): string {
  return Array.from({ length: 64 }, () => Math.floor(r() * 16).toString(16)).join("");
}

function iso(ms: number): string {
  return new Date(ms).toISOString().replace(/\.\d{3}Z$/, "Z");
}

/** The people in the sample case. */
export const SAMPLE_HANDLES: Handle[] = [
  { key: "+15555550142", raw: "+15555550142", display_name: "Alex Example", service: "IMessage" },
  { key: "+15555550108", raw: "+15555550108", display_name: "Jordan Sample", service: "Sms" },
  { key: "riley.coach@example.com", raw: "riley.coach@example.com", display_name: "Riley Coach", service: "IMessage" },
  { key: "+15555550163", raw: "+15555550163", display_name: "Morgan Teacher", service: "IMessage" },
  { key: "+15555550175", raw: "+15555550175", display_name: null, service: "Sms" },
];

/** The conversations in the sample case. */
export const SAMPLE_CHATS: Chat[] = [
  { guid: "iMessage;-;+15555550142", display_name: null, participants: ["+15555550142"], is_group: false, service: "IMessage" },
  { guid: "SMS;-;+15555550108", display_name: null, participants: ["+15555550108"], is_group: false, service: "Sms" },
  {
    guid: "iMessage;+;chat550100",
    display_name: "Saturday carpool",
    participants: ["+15555550142", "riley.coach@example.com", "+15555550163"],
    is_group: true,
    service: "IMessage",
  },
  { guid: "SMS;-;+15555550175", display_name: null, participants: ["+15555550175"], is_group: false, service: "Sms" },
];

/** WhatsApp people and chats in "My iPhone" (fictional). Not in the starting sample case; they come in when imported. */
export const WHATSAPP_HANDLES: Handle[] = [
  { key: "15555550142@s.whatsapp.net", raw: "15555550142@s.whatsapp.net", display_name: "Alex Example", service: "WhatsApp" },
  { key: "15555550191@s.whatsapp.net", raw: "15555550191@s.whatsapp.net", display_name: "Casey Neighbor", service: "WhatsApp" },
  { key: "15555550163@s.whatsapp.net", raw: "15555550163@s.whatsapp.net", display_name: "Morgan Teacher", service: "WhatsApp" },
  { key: "123456789012345@lid", raw: "123456789012345@lid", display_name: null, service: "WhatsApp" },
];

/** WhatsApp chats in "My iPhone", and the one a chat export brings in. */
export const WHATSAPP_CHATS: Chat[] = [
  { guid: "whatsapp:15555550142@s.whatsapp.net", display_name: null, participants: ["15555550142@s.whatsapp.net"], is_group: false, service: "WhatsApp" },
  {
    guid: "whatsapp:120363000000000077@g.us",
    display_name: "School run parents",
    participants: ["15555550142@s.whatsapp.net", "15555550191@s.whatsapp.net", "15555550163@s.whatsapp.net", "123456789012345@lid"],
    is_group: true,
    service: "WhatsApp",
  },
  { guid: "whatsapp:15555550191@s.whatsapp.net", display_name: null, participants: ["15555550191@s.whatsapp.net"], is_group: false, service: "WhatsApp" },
];

/** The chat a mock WhatsApp chat export brings in. */
export const EXPORT_CHAT: Chat = {
  guid: "whatsapp-export:alex-example",
  display_name: "Alex Example (chat export)",
  participants: ["whatsapp-export:Alex Example"],
  is_group: false,
  service: "WhatsApp",
};
const EXPORT_HANDLE: Handle = { key: "whatsapp-export:Alex Example", raw: "Alex Example", display_name: "Alex Example", service: "WhatsApp" };

/** The WhatsApp conversations "My iPhone" lists, most messages first. */
export function whatsappThreads(): ThreadSummary[] {
  const byKey = new Map(WHATSAPP_HANDLES.map((h) => [h.key, h]));
  const counts: Record<string, [number, string, string]> = {
    "whatsapp:15555550142@s.whatsapp.net": [1284, "2025-02-03T15:12:00Z", "2026-11-27T21:40:00Z"],
    "whatsapp:120363000000000077@g.us": [356, "2025-08-25T12:03:00Z", "2026-11-20T13:15:00Z"],
    "whatsapp:15555550191@s.whatsapp.net": [41, "2026-03-14T16:30:00Z", "2026-10-02T18:05:00Z"],
  };
  return WHATSAPP_CHATS.map((chat) => {
    const [n, first, last] = counts[chat.guid] ?? [0, null, null];
    return {
      chat_guid: chat.guid,
      chat_identifier: chat.guid.replace(/^whatsapp:/, ""),
      display_name: chat.display_name,
      is_group: chat.is_group,
      service: chat.service,
      participants: chat.participants.map((k) => byKey.get(k)).filter((h): h is Handle => !!h),
      message_count: n,
      first_utc: first,
      last_utc: last,
    };
  });
}

const FROM_ALEX = [
  "Can you do pickup Friday at 5:30 instead of 6?",
  "I'm running about 20 minutes late, sorry.",
  "Please make sure the inhaler goes in the backpack.",
  "I won't be able to make the exchange this weekend.",
  "We agreed on alternating holidays. I'd like Thanksgiving this year.",
  "Can we talk about the school fees? I sent half yesterday.",
  "Pickup is at the library today, not the school.",
  "The dentist moved the appointment to Tuesday at 4.",
  "I'll bring the soccer cleats on Saturday.",
  "Please answer your phone when I call about the kids.",
  "I paid for the field trip. Can you send your half?",
  "The kids said they want to stay with me this week.",
  "Running late, there's an accident on the highway.",
  "I can't do Wednesday. Can we swap for Thursday?",
  "Did the report card come to you? I didn't get it.",
  "OK, confirmed for 6 at the usual place.",
  "Stop changing the schedule at the last minute.",
  "Fine. I'll be there.",
  "Summer camp registration closes Friday.",
  "I need the passports back by the 15th.",
];

const FROM_ME = [
  "Friday at 6 works, as in the parenting plan.",
  "Thanks for letting me know.",
  "Yes, the inhaler is in the front pocket.",
  "That's the third missed exchange this month. Please confirm Sunday.",
  "The plan says we alternate. You had Thanksgiving last year.",
  "I sent my half of the fees on the 2nd. Receipt attached.",
  "Got it, library at 3:15.",
  "Tuesday at 4 is fine, I'll take them.",
  "Please reply in writing so we both have it.",
  "I'm at the exchange point now. It's 6:05.",
  "I've sent my half of the field trip money.",
  "Let's keep to the schedule we agreed on.",
  "Thursday works. Same time?",
  "The report card is in the school portal under documents.",
  "Confirmed.",
  "Can we keep these messages about the kids only?",
  "Registration is done, confirmation number is in my email.",
  "I'll bring the passports to the exchange on the 14th.",
  "Waited until 6:30, nobody came. Heading home.",
  "OK.",
];

const FROM_OTHERS = [
  "Practice is moved to 10 because of the rain.",
  "Can someone drive on Saturday? I have the van this week.",
  "Thanks for the snacks!",
  "Reminder: picture day is Thursday.",
  "Parent conference sign-ups are open until Monday.",
  "Is anyone going to the tournament on the 12th?",
  "Grandma's birthday dinner is Sunday at 5.",
  "Call me when you can.",
  "Hi, this is about the account ending 0199. Please call back.",
  "The kids did great today.",
];

/** Everything the sample vault holds. */
export interface SampleCase {
  handles: Handle[];
  chats: Chat[];
  messages: Message[];
  attachments: Attachment[];
  documents: Document[];
  /** guid → tags. */
  tags: Map<string, Set<string>>;
}

/** Tag presets also used by the mock. */
const PRESETS = [
  "Custody / Parenting Time",
  "Missed Exchange",
  "Disparagement / Alienation",
  "Financial / Assets",
  "Threats / Harassment",
  "Medical / School",
  "Contradiction",
  "Agreement / Promise",
];

const START = Date.UTC(2025, 0, 6, 14, 0, 0);
const END = Date.UTC(2026, 9, 28, 23, 0, 0);

/**
 * Builds `messageCount` messages spread over Jan 2025–Oct 2026 in the given chats, plus
 * `documentCount` documents. Default 2,860 + 140 = 3,000 timeline items.
 */
export function buildSampleCase(
  messageCount = 2860,
  documentCount = 140,
  chatGuids: string[] | null = null,
  seed = 20261202,
): SampleCase {
  const r = rng(seed);
  // WhatsApp chats exist only when asked for by GUID (an import), so the starting case is unchanged.
  const all = chatGuids ? [...SAMPLE_CHATS, ...WHATSAPP_CHATS, EXPORT_CHAT] : SAMPLE_CHATS;
  const chats = all.filter((c) => !chatGuids || chatGuids.includes(c.guid));
  const handleKeys = new Set(chats.flatMap((c) => c.participants));
  const handles = [...SAMPLE_HANDLES, ...WHATSAPP_HANDLES, EXPORT_HANDLE].filter((h) => handleKeys.has(h.key));
  const messages: Message[] = [];
  const attachments: Attachment[] = [];
  const tags = new Map<string, Set<string>>();
  const weights = chats.map((c) =>
    c.guid.includes("550142") && !c.is_group ? 0.72 : c.is_group ? 0.14 : c.guid.includes("0108") ? 0.1 : 0.04,
  );
  const wsum = weights.reduce((a, b) => a + b, 0) || 1;

  // Bursts: a burst is a short exchange in one chat on one afternoon.
  let rowid = 1000;
  while (messages.length < messageCount && chats.length > 0) {
    let x = r() * wsum;
    let ci = 0;
    while (ci < weights.length - 1 && x > (weights[ci] ?? 0)) {
      x -= weights[ci] ?? 0;
      ci += 1;
    }
    const chat = chats[ci];
    if (!chat) break;
    let t = START + Math.floor(r() * (END - START));
    const len = 2 + Math.floor(r() * 7);
    for (let k = 0; k < len && messages.length < messageCount; k += 1) {
      t += Math.floor(30_000 + r() * 900_000);
      const fromMe = r() < 0.45;
      const sender = fromMe ? null : pick(r, chat.participants);
      const pool = fromMe ? FROM_ME : sender === "+15555550142" || sender === "15555550142@s.whatsapp.net" || sender === EXPORT_HANDLE.key ? FROM_ALEX : FROM_OTHERS;
      const service: Service = chat.service;
      const guid = uuid(r);
      const sent = iso(t);
      const m: Message = {
        guid,
        source_rowid: rowid++,
        chat_guid: chat.guid,
        sender,
        is_from_me: fromMe,
        service,
        sent_utc: sent,
        delivered_utc: iso(t + 2000),
        read_utc: r() < 0.7 ? iso(t + 60_000 + Math.floor(r() * 600_000)) : null,
        edited_utc: null,
        text: pick(r, pool),
        subject: null,
        edit_history: [],
        unsent: false,
        unsent_parts: 0,
        unsent_utc: null,
        recently_deleted: false,
        deleted_utc: null,
        reply_to_guid: null,
        tapbacks: [],
        attachment_guids: [],
      };
      const roll = r();
      if (roll < 0.01) {
        m.edited_utc = iso(t + 90_000);
        m.edit_history = [{ text: "I can do pickup Friday at 5.", at_utc: sent }];
      } else if (roll < 0.015) {
        m.unsent = true;
        m.unsent_utc = iso(t + 45_000);
        m.text = null;
      } else if (roll < 0.018) {
        m.recently_deleted = true;
        m.deleted_utc = iso(t + 86_400_000 * 3);
      }
      if (r() < 0.05) {
        const tb: Tapback = {
          from: fromMe ? (chat.participants[0] ?? null) : null,
          kind: pick(r, ["Love", "Like", "Laugh", "Emphasize", "Question"] as const),
          removed: false,
          at_utc: iso(t + 120_000),
        };
        m.tapbacks.push(tb);
      }
      if (r() < 0.03) {
        const ag = uuid(r);
        m.attachment_guids.push(ag);
        const missing = r() < 0.15;
        attachments.push({
          guid: ag,
          message_guid: guid,
          device_path: `~/Library/SMS/Attachments/${ag.slice(0, 2).toLowerCase()}/IMG_${1000 + attachments.length}.HEIC`,
          transfer_name: `IMG_${1000 + attachments.length}.HEIC`,
          mime_type: "image/heic",
          uti: "public.heic",
          size_bytes: 1_200_000 + Math.floor(r() * 2_000_000),
          sha256: missing ? null : sha(r),
          local_path: null,
          rendition: null,
          missing,
        });
      }
      const prev = messages[messages.length - 1];
      if (prev && prev.chat_guid === chat.guid && r() < 0.04) m.reply_to_guid = prev.guid;
      messages.push(m);
      if (r() < 0.015) tags.set(guid, new Set([pick(r, PRESETS)]));
      else if (r() < 0.004) tags.set(guid, new Set(["For exhibit"]));
    }
  }
  messages.sort((a, b) => a.sent_utc.localeCompare(b.sent_utc) || a.source_rowid - b.source_rowid);

  const documents = buildDocuments(documentCount, r);
  return { handles, chats, messages, attachments, documents, tags };
}

/** Builds fictional documents; the last six have no date. */
export function buildDocuments(count: number, r: () => number): Document[] {
  const out: Document[] = [];
  const specs: Array<{
    kind: DocumentKind;
    title: (i: number, d: Date) => string;
    name: (i: number) => string;
    mime: string;
    method: TextMethod;
    source: DateSource;
    text: string;
  }> = [
    {
      kind: "Pdf",
      title: (_i, d) => `Bank statement, ${d.toLocaleString("en-US", { month: "long", year: "numeric", timeZone: "UTC" })}`,
      name: (i) => `statement-${String(i).padStart(3, "0")}.pdf`,
      mime: "application/pdf",
      method: "Embedded",
      source: "PdfMetadata",
      text: "Example Community Bank. Account ending 0199. Opening balance $2,140.18. Transfer to A. Example $350.00. Closing balance $1,604.52.",
    },
    {
      kind: "Email",
      title: () => "Re: Holiday schedule",
      name: (i) => `holiday-schedule-${i}.eml`,
      mime: "message/rfc822",
      method: "Embedded",
      source: "EmailHeader",
      text: "From: alex@example.com. I will keep the children through New Year's Day and return them on the 2nd at noon.",
    },
    {
      kind: "Image",
      title: (i) => `Screenshot ${i}`,
      name: (i) => `IMG_${4000 + i}.PNG`,
      mime: "image/png",
      method: { Ocr: { engine: "Apple Vision" } },
      source: "Exif",
      text: "Missed call Alex Example 6:12 PM. Missed call Alex Example 6:20 PM. Voicemail (0:42).",
    },
    {
      kind: "Pdf",
      title: () => "School notice: conference schedule",
      name: (i) => `school-notice-${i}.pdf`,
      mime: "application/pdf",
      method: { Ocr: { engine: "Apple Vision" } },
      source: "DetectedInText",
      text: "Example Elementary School. Parent-teacher conferences will be held on March 3, 2025 from 3:00 to 6:00 PM.",
    },
    {
      kind: "Docx",
      title: () => "Notes for attorney",
      name: (i) => `notes-for-attorney-${i}.docx`,
      mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      method: "Embedded",
      source: "FileModified",
      text: "Timeline of missed exchanges. List of dates where pickup did not happen as agreed.",
    },
    {
      kind: "Csv",
      title: () => "Shared expenses",
      name: (i) => `shared-expenses-${i}.csv`,
      mime: "text/csv",
      method: "Embedded",
      source: "DetectedInText",
      text: "date,item,amount,paid_by\n2025-02-01,School lunch,42.00,me\n2025-02-05,Soccer fees,120.00,Alex",
    },
  ];
  for (let i = 0; i < count; i += 1) {
    const spec = specs[i % specs.length];
    if (!spec) break;
    const t = START + Math.floor(r() * (END - START));
    const d = new Date(t);
    const undated = i >= count - 6;
    const isEmail = spec.kind === "Email";
    out.push({
      id: uuid(r).toLowerCase(),
      sha256: sha(r),
      size_bytes: 20_000 + Math.floor(r() * 3_000_000),
      original_name: spec.name(i),
      original_path: `/Users/example/Documents/Case files/${spec.name(i)}`,
      kind: spec.kind,
      mime_type: spec.mime,
      title: spec.title(i, d),
      text: spec.text,
      text_method: spec.method,
      document_date_utc: undated ? null : iso(t),
      date_source: undated ? null : spec.source,
      detected_dates: spec.source === "DetectedInText" ? [{ date: "2025-03-03", snippet: "held on March 3, 2025 from 3:00" }] : [],
      email: isEmail
        ? {
            from: "Alex Example <alex@example.com>",
            to: ["me@example.com"],
            cc: [],
            subject: "Re: Holiday schedule",
            message_id: `<${uuid(r)}@example.com>`,
            attachment_names: [],
          }
        : null,
      page_count: spec.kind === "Pdf" ? 1 + Math.floor(r() * 6) : null,
      local_path: null,
      notes: undated ? ["No date was found in this file. You can set one."] : [],
    });
  }
  return out;
}

/** What the fictional voice notes say (machine transcripts in the mock). */
const VOICE_LINES_ALEX = [
  "Hi, it's Alex. I'm stuck at work, so I'll be there around six thirty instead of six. Sorry about that.",
  "Just calling about the dentist on Tuesday. They moved it to four o'clock, so can you take them?",
  "Hey, I'm outside the library now. Let me know when the kids are ready.",
  "I need you to call me back about the holiday schedule. I'd like to sort out Thanksgiving this week.",
  "Can you make sure the soccer bag goes with them on Saturday? The cleats are in the car.",
  "I sent my half of the school fees this morning, the receipt should be in your email.",
];
const VOICE_LINES_ME = [
  "Hi, it's me. I'm at the exchange point now, it's five past six. I'll wait here until half past.",
  "Just letting you know the inhaler is in the front pocket of the backpack.",
  "The parent conference is on Monday at three fifteen if you want to come.",
  "I'd rather we keep the schedule as it is in the plan, so Friday at six works.",
];

/** One voice note in the sample case: the attachment, its length and what it says. */
export interface VoiceNote {
  message_guid: string;
  attachment_guid: string;
  sha256: string;
  duration_ms: number;
  transcript: string;
  /** The recording can't be decoded (the overnight review lists it under Things to check). */
  unreadable: boolean;
}

/**
 * Turns `count` short messages of the main conversation into voice notes (iMessage audio
 * messages carry no text). Uses its own seed, so the rest of the sample case is unchanged.
 */
export function addVoiceNotes(c: SampleCase, count = 41): VoiceNote[] {
  const r = rng(4141);
  const plain = new Set(["OK.", "Confirmed.", "Fine. I'll be there.", "Thanks for letting me know.", "Got it, library at 3:15.", "Thursday works. Same time?"]);
  const chat = "iMessage;-;+15555550142";
  const pool = c.messages.filter((m) => m.chat_guid === chat && m.text !== null && plain.has(m.text) && m.attachment_guids.length === 0);
  const step = Math.max(1, Math.floor(pool.length / count));
  const out: VoiceNote[] = [];
  for (let i = 0; i < pool.length && out.length < count; i += step) {
    const m = pool[i];
    if (!m) continue;
    const guid = uuid(r);
    const hash = sha(r);
    const lines = m.is_from_me ? VOICE_LINES_ME : VOICE_LINES_ALEX;
    const transcript = pick(r, lines);
    const duration_ms = 12_000 + Math.floor(r() * 66_000);
    m.text = null;
    m.attachment_guids = [guid];
    c.attachments.push({
      guid,
      message_guid: m.guid,
      device_path: `~/Library/SMS/Attachments/${guid.slice(0, 2).toLowerCase()}/Audio Message.caf`,
      transfer_name: "Audio Message.caf",
      mime_type: "audio/x-caf",
      uti: "com.apple.coreaudio-format",
      size_bytes: Math.round(duration_ms * 3.2),
      sha256: hash,
      local_path: null,
      rendition: null,
      missing: false,
    });
    out.push({ message_guid: m.guid, attachment_guid: guid, sha256: hash, duration_ms, transcript, unreadable: out.length === 7 || out.length === 30 });
  }
  return out;
}

/** True for an attachment the app treats as a voice note (the vault's audio rules, simplified). */
export function isAudioAttachment(a: Attachment): boolean {
  const name = (a.transfer_name ?? a.device_path ?? "").toLowerCase();
  return (a.mime_type ?? "").startsWith("audio/") || /\.(opus|ogg|oga|caf|m4a|mp3|wav|aac|aif|aiff|flac)$/.test(name);
}

/** Threads a source would list (ranked by count), from a sample case. */
export function threadsFor(c: SampleCase): ThreadSummary[] {
  const byKey = new Map(SAMPLE_HANDLES.map((h) => [h.key, h]));
  return SAMPLE_CHATS.map((chat) => {
    const msgs = c.messages.filter((m) => m.chat_guid === chat.guid);
    return {
      chat_guid: chat.guid,
      chat_identifier: chat.is_group ? "chat550100" : (chat.participants[0] ?? null),
      display_name: chat.display_name,
      is_group: chat.is_group,
      service: chat.service,
      participants: chat.participants.map((k) => byKey.get(k)).filter((h): h is Handle => !!h),
      message_count: msgs.length,
      first_utc: msgs[0]?.sent_utc ?? null,
      last_utc: msgs[msgs.length - 1]?.sent_utc ?? null,
    };
  }).sort((a, b) => b.message_count - a.message_count);
}
