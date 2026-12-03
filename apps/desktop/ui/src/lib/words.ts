import { formatPhone } from "./format.ts";
/** Plain-language labels for the enums that cross the IPC boundary. */
import type {
  Attachment,
  Chat,
  DateSource,
  DocumentKind,
  ExportStage,
  Handle,
  ImportStage,
  Service,
  TapbackKind,
  TextMethod,
} from "../ipc-types.ts";

/** "iMessage", "SMS", "RCS", "WhatsApp" or the raw name. */
export function serviceLabel(s: Service): string {
  if (typeof s === "object") return s.Other;
  return { IMessage: "iMessage", Sms: "SMS", Rcs: "RCS", WhatsApp: "WhatsApp" }[s];
}

/** "PDF", "Email", ... */
export function documentKindLabel(k: DocumentKind): string {
  if (typeof k === "object") return k.Other;
  return {
    Pdf: "PDF",
    Email: "Email",
    Image: "Picture",
    Text: "Text file",
    Markdown: "Text file",
    Csv: "Spreadsheet (CSV)",
    Docx: "Word document",
  }[k];
}

/** Where a document's date came from, in words. */
export function dateSourceLabel(s: DateSource | null): string {
  switch (s) {
    case "EmailHeader":
      return "from the email itself";
    case "PdfMetadata":
      return "from the PDF's details";
    case "Exif":
      return "from the photo's details";
    case "DetectedInText":
      return "found in the text";
    case "FileModified":
      return "when the file was last changed (weakest)";
    case "UserSet":
      return "set by you";
    case null:
      return "no date found";
  }
}

/** Whether text was read from pixels. */
export function textMethodLabel(m: TextMethod): string {
  if (m === "Embedded") return "Text was in the file";
  if (m === "None") return "No text could be read";
  return `Text read from the picture (${m.Ocr.engine})`;
}

/** True when the text came from OCR. */
export function isOcr(m: TextMethod): boolean {
  return typeof m === "object" && "Ocr" in m;
}

/** "Loved", "Liked", ... */
export function tapbackLabel(k: TapbackKind): string {
  if (typeof k === "object") return "Emoji" in k ? `Reacted ${k.Emoji}` : `Reacted (${k.Other})`;
  return {
    Love: "Loved",
    Like: "Liked",
    Dislike: "Disliked",
    Laugh: "Laughed at",
    Emphasize: "Emphasized",
    Question: "Questioned",
    Sticker: "Sent a sticker on",
  }[k];
}

/** Import stage names in words. */
export function importStageLabel(s: ImportStage): string {
  return {
    Opening: "Opening the backup",
    ReadingContacts: "Reading contact names",
    ReadingMessages: "Reading messages",
    CopyingAttachments: "Copying pictures and files",
    CopyingRecordings: "Copying Voice Memos",
    Saving: "Saving into your case",
    Checking: "Confirming it was saved",
  }[s];
}

/** Export stage names in words. */
export function exportStageLabel(s: ExportStage): string {
  return {
    Gathering: "Gathering messages",
    Rendering: "Laying out pages",
    Writing: "Writing files",
    Hashing: "Taking a fingerprint of each file",
  }[s];
}

/** A person's name, or their number/email when no name is known. */
export function handleName(h: Handle | undefined, fallback: string): string {
  return h?.display_name ?? (h?.raw ? formatPhone(h.raw) : fallback);
}

/** A conversation's label: its name, or the people in it. */
export function chatLabel(chat: Chat, handles: Map<string, Handle>): string {
  if (chat.display_name) return chat.display_name;
  const names = chat.participants.map((k) => handleName(handles.get(k), k));
  return names.length ? names.join(", ") : "Unnamed conversation";
}

/** Family-law tag presets (SPEC 5.3), in the order they are offered. */
export const TAG_PRESETS = [
  "Custody / Parenting Time",
  "Missed Exchange",
  "Disparagement / Alienation",
  "Financial / Assets",
  "Threats / Harassment",
  "Medical / School",
  "Contradiction",
  "Agreement / Promise",
] as const;

/** True for a voice note or other audio file (by type, or by name when the type is missing). */
export function isAudioAttachment(a: Pick<Attachment, "mime_type" | "transfer_name" | "device_path">): boolean {
  const name = (a.transfer_name ?? a.device_path ?? "").toLowerCase();
  return (a.mime_type ?? "").startsWith("audio/") || /\.(opus|ogg|oga|caf|m4a|mp3|wav|aac|aif|aiff|flac|amr)$/.test(name);
}

/** The overlay tag "Add to exhibit" applies (stored under this name). */
export const EXHIBIT_TAG = "For exhibit";

/** The one name she sees for that tag, everywhere. */
export const EXHIBIT_TAG_NAME = "For my exhibit";

/** A tag as she sees it (the exhibit tag by its one display name). */
export function tagName(tag: string): string {
  return tag === EXHIBIT_TAG ? EXHIBIT_TAG_NAME : tag;
}

/** Model names for iPhone product types (from Apple's published identifiers). */
const IPHONE_MODELS: Record<string, string> = {
  "iPhone10,1": "iPhone 8",
  "iPhone10,4": "iPhone 8",
  "iPhone10,2": "iPhone 8 Plus",
  "iPhone10,5": "iPhone 8 Plus",
  "iPhone10,3": "iPhone X",
  "iPhone10,6": "iPhone X",
  "iPhone11,2": "iPhone XS",
  "iPhone11,4": "iPhone XS Max",
  "iPhone11,6": "iPhone XS Max",
  "iPhone11,8": "iPhone XR",
  "iPhone12,1": "iPhone 11",
  "iPhone12,3": "iPhone 11 Pro",
  "iPhone12,5": "iPhone 11 Pro Max",
  "iPhone12,8": "iPhone SE (2nd generation)",
  "iPhone13,1": "iPhone 12 mini",
  "iPhone13,2": "iPhone 12",
  "iPhone13,3": "iPhone 12 Pro",
  "iPhone13,4": "iPhone 12 Pro Max",
  "iPhone14,4": "iPhone 13 mini",
  "iPhone14,5": "iPhone 13",
  "iPhone14,2": "iPhone 13 Pro",
  "iPhone14,3": "iPhone 13 Pro Max",
  "iPhone14,6": "iPhone SE (3rd generation)",
  "iPhone14,7": "iPhone 14",
  "iPhone14,8": "iPhone 14 Plus",
  "iPhone15,2": "iPhone 14 Pro",
  "iPhone15,3": "iPhone 14 Pro Max",
  "iPhone15,4": "iPhone 15",
  "iPhone15,5": "iPhone 15 Plus",
  "iPhone16,1": "iPhone 15 Pro",
  "iPhone16,2": "iPhone 15 Pro Max",
  "iPhone17,3": "iPhone 16",
  "iPhone17,4": "iPhone 16 Plus",
  "iPhone17,1": "iPhone 16 Pro",
  "iPhone17,2": "iPhone 16 Pro Max",
  "iPhone17,5": "iPhone 16e",
};

/** "iPhone 15 Pro Max" for "iPhone16,2"; null when the type is unknown (the raw code is never shown). */
export function deviceModelName(productType: string | null | undefined): string | null {
  if (!productType) return null;
  return IPHONE_MODELS[productType] ?? (productType.startsWith("iPad") ? "iPad" : null);
}
