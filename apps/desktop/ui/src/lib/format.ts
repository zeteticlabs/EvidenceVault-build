/**
 * Date and number formatting. Every timestamp from Rust is UTC; local time is applied here
 * with an explicit IANA time zone, never the browser's implicit one.
 */

const cache = new Map<string, Intl.DateTimeFormat>();

function fmt(tz: string, opts: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = tz + JSON.stringify(opts);
  let f = cache.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", { timeZone: tz, ...opts });
    cache.set(key, f);
  }
  return f;
}

/** True when `tz` is a time zone this runtime knows. */
export function isValidTimeZone(tz: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: tz });
    return true;
  } catch {
    return false;
  }
}

/** The computer's own zone, or UTC when unknown. */
export function systemTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** Every zone this runtime knows, for pickers. */
export function allTimeZones(): string[] {
  const intl = Intl as unknown as { supportedValuesOf?: (k: string) => string[] };
  const list = intl.supportedValuesOf ? intl.supportedValuesOf("timeZone") : [];
  return list.includes("UTC") ? list : ["UTC", ...list];
}

function parts(utc: string, tz: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const p of fmt(tz, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
  }).formatToParts(new Date(utc))) {
    out[p.type] = p.value;
  }
  return out;
}

/** `YYYY-MM-DD` of the instant in `tz` (groups timeline items by local day). */
export function dayKey(utc: string, tz: string): string {
  const p = parts(utc, tz);
  return `${p.year}-${p.month}-${p.day}`;
}

/** "Tuesday, March 4, 2025" in `tz`. */
export function formatDayHeader(utc: string, tz: string): string {
  return fmt(tz, { weekday: "long", year: "numeric", month: "long", day: "numeric" }).format(
    new Date(utc),
  );
}

/** "3:42 PM" in `tz`. */
export function formatTime(utc: string, tz: string): string {
  return fmt(tz, { hour: "numeric", minute: "2-digit" }).format(new Date(utc));
}

/** "Mar 4, 2025" in `tz`. */
export function formatDate(utc: string, tz: string): string {
  return fmt(tz, { year: "numeric", month: "short", day: "numeric" }).format(new Date(utc));
}

/** "Mar 4, 2025, 3:42:10 PM CST": full stamp with the zone's short name. */
export function formatDateTime(utc: string, tz: string): string {
  return fmt(tz, {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
    second: "2-digit",
    timeZoneName: "short",
  }).format(new Date(utc));
}

/** "2025-03-04 21:42:10 UTC". */
export function formatUtc(utc: string): string {
  const p = parts(utc, "UTC");
  return `${p.year}-${p.month}-${p.day} ${p.hour}:${p.minute}:${p.second} UTC`;
}

/** "Mar 2025 to Oct 2026" for a range; handles one side missing. */
export function formatRange(first: string | null, last: string | null, tz: string): string {
  const m = (u: string) => fmt(tz, { year: "numeric", month: "short" }).format(new Date(u));
  if (first && last) {
    const a = m(first);
    const b = m(last);
    return a === b ? a : `${a} to ${b}`;
  }
  if (first) return `from ${m(first)}`;
  if (last) return `until ${m(last)}`;
  return "no dates yet";
}

/** Offset of `tz` from UTC at `utc`, in minutes (e.g. -360 for CST). */
export function offsetMinutes(utc: string, tz: string): number {
  const p = parts(utc, tz);
  const asUtc = Date.UTC(
    Number(p.year),
    Number(p.month) - 1,
    Number(p.day),
    Number(p.hour) % 24,
    Number(p.minute),
    Number(p.second),
  );
  const real = Math.floor(new Date(utc).getTime() / 1000) * 1000;
  return Math.round((asUtc - real) / 60000);
}

/**
 * Converts a wall-clock date (`YYYY-MM-DD`) and optional time (`HH:MM`) in `tz` to a UTC
 * RFC 3339 string. Used by date pickers so "March 3" means March 3 where the person lives.
 * Returns null for an invalid date.
 */
export function localToUtc(date: string, time: string | null, tz: string): string | null {
  const dm = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!dm) return null;
  const tm = time ? /^(\d{2}):(\d{2})$/.exec(time) : null;
  if (time && !tm) return null;
  const [y, mo, d] = [Number(dm[1]), Number(dm[2]), Number(dm[3])];
  const [h, mi] = tm ? [Number(tm[1]), Number(tm[2])] : [0, 0];
  if (mo < 1 || mo > 12 || d < 1 || d > 31 || h > 23 || mi > 59) return null;
  const guess = Date.UTC(y, mo - 1, d, h, mi);
  if (new Date(guess).getUTCDate() !== d) return null;
  // Two passes settle DST edges: apply the offset at the guess, then at the result.
  let t = guess - offsetMinutes(new Date(guess).toISOString(), tz) * 60000;
  t = guess - offsetMinutes(new Date(t).toISOString(), tz) * 60000;
  return new Date(t).toISOString().replace(".000Z", "Z");
}

/** End of a local day (23:59:59) in `tz`, as UTC; for inclusive "until" filters. */
export function localEndOfDayUtc(date: string, tz: string): string | null {
  const start = localToUtc(date, "23:59", tz);
  if (!start) return null;
  return new Date(new Date(start).getTime() + 59_000).toISOString().replace(".000Z", "Z");
}

/** UTC instant → `YYYY-MM-DD` in `tz`, for date inputs. */
export function utcToLocalDate(utc: string, tz: string): string {
  return dayKey(utc, tz);
}

/** 1234 → "1,234". */
export function formatCount(n: number): string {
  return n.toLocaleString("en-US");
}

/** "1 message" / "3 messages". */
export function plural(n: number, one: string, many = `${one}s`): string {
  return `${formatCount(n)} ${n === 1 ? one : many}`;
}

/** 1536 → "1.5 KB". */
export function formatBytes(n: number): string {
  if (n < 1024) return `${n} bytes`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/** First 8 and last 8 hex digits: "3fa2c1d0…9b77e012". */
export function shortHash(h: string): string {
  return h.length > 20 ? `${h.slice(0, 8)}…${h.slice(-8)}` : h;
}

/** True on a Mac, where shortcuts use ⌘ and folders open in Finder. */
export function isMacPlatform(): boolean {
  return typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);
}

/** True on Windows, where folders open in File Explorer and backups come from Apple Devices or iTunes. */
export function isWindowsPlatform(): boolean {
  return typeof navigator !== "undefined" && /Win/i.test(navigator.platform || navigator.userAgent);
}

/** The words on a button that shows a file in the system's file browser. */
export function revealLabel(): string {
  if (isMacPlatform()) return "Show in Finder";
  if (isWindowsPlatform()) return "Show in File Explorer";
  return "Show in folder";
}

/**
 * Shows a phone number the same way everywhere: "+15555550142" → "+1 (555) 555-0142".
 * Only North American numbers in that exact shape are reformatted; anything else (emails,
 * other countries, short codes) is shown as stored. Display only: search and records keep the raw value.
 */
export function formatPhone(raw: string): string {
  // WhatsApp ids: "15555550142@s.whatsapp.net" is that phone number; "@lid" ids hide it.
  const wa = /^(\d{6,15})@s\.whatsapp\.net$/.exec(raw.trim());
  if (wa) return formatPhone(`+${wa[1]}`);
  if (/^\d+@lid$/.test(raw.trim())) return "WhatsApp user (number hidden)";
  const m = /^\+1(\d{3})(\d{3})(\d{4})$/.exec(raw.trim());
  return m ? `+1 (${m[1]}) ${m[2]}-${m[3]}` : raw;
}

/**
 * The cloud service a folder syncs to, when its path shows one (OneDrive, which most new
 * Windows PCs turn on for Documents and Desktop, and iCloud Drive, Dropbox, Google Drive), with
 * a folder next to it that does not sync (`suggestion`, named `name`) and the folder that would
 * hold it (`parent`, where a folder picker can open). `null` for other folders.
 */
export function cloudSyncedFolder(
  path: string,
  name = "Evidence Vault cases",
): { service: string; suggestion: string | null; parent: string | null } | null {
  const sep = path.includes("\\") ? "\\" : "/";
  const parts = path.split(/[\\/]/);
  const services: Array<[RegExp, string]> = [
    [/^OneDrive( - .+)?$/i, "OneDrive"],
    [/^Mobile Documents$/i, "iCloud Drive"],
    [/^iCloud Drive$/i, "iCloud Drive"],
    [/^Dropbox( \(.+\))?$/i, "Dropbox"],
    [/^(Google Drive|My Drive)$/i, "Google Drive"],
  ];
  for (const [i, part] of parts.entries()) {
    const hit = services.find(([re]) => re.test(part));
    if (hit) {
      const above = parts.slice(0, i).join(sep);
      return { service: hit[1], suggestion: above ? `${above}${sep}${name}` : null, parent: above || null };
    }
  }
  return null;
}

/** 2.5 → "2½", 3 → "3": hours to the half, the way people say them. */
function halves(h: number): string {
  const whole = Math.floor(h);
  const half = h - whole >= 0.5;
  if (whole === 0) return half ? "½" : "0";
  return `${whole}${half ? "½" : ""}`;
}

/**
 * A time range in plain words, rounded outward so it is never a best case: the low end rounds
 * down, the high end rounds up. "about 3½ to 5 hours", "about 10 to 15 minutes", "about 45
 * minutes to 1½ hours"; under a minute: "less than a minute". (docs/OVERNIGHT.md section 1.4
 * calls it `formatRange`; that name already formats date ranges here, see Contract changes.)
 */
export function formatDurationRange(low_s: number, high_s: number): string {
  const lo = Math.max(0, Math.min(low_s, high_s));
  const hi = Math.max(0, Math.max(low_s, high_s));
  if (hi < 60) return "less than a minute";
  const hiMin = hi / 60;
  if (hiMin <= 60) {
    const step = hiMin <= 15 ? 1 : 5;
    const a = Math.floor(lo / 60 / step) * step;
    const b = Math.min(60, Math.ceil(hiMin / step) * step);
    const bWords = b === 60 ? "1 hour" : `${b} ${b === 1 ? "minute" : "minutes"}`;
    if (a === 0) return `up to ${bWords}`;
    if (a === b) return `about ${bWords}`;
    return b === 60 ? `about ${a} minutes to 1 hour` : `about ${a} to ${b} minutes`;
  }
  const b = Math.ceil((hi / 3600) * 2) / 2;
  const bWords = `${halves(b)} hours`;
  const loMin = lo / 60;
  if (loMin < 60) {
    const a = Math.floor(loMin / 5) * 5;
    if (a === 0) return `up to ${bWords}`;
    return `about ${a} minutes to ${bWords}`;
  }
  const a = Math.floor((lo / 3600) * 2) / 2;
  if (a === b) return `about ${a === 1 ? "1 hour" : `${halves(a)} hours`}`;
  return `about ${halves(a)} to ${bWords}`;
}

/** "about 2 to 3 hours left", "less than a minute left". */
export function formatTimeLeft(low_s: number, high_s: number): string {
  return `${formatDurationRange(low_s, high_s)} left`;
}

/** 75_000 → "1:15" (minutes and seconds of a voice note). */
export function formatClock(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** "2024-03" → "March 2024". */
export function monthLabel(month: string): string {
  const m = /^(\d{4})-(\d{2})$/.exec(month);
  if (!m) return month;
  return new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, 15)).toLocaleString("en-US", { month: "long", year: "numeric", timeZone: "UTC" });
}

/** "2024-03" → "Mar 2024" (short, for bar labels). */
export function monthShort(month: string): string {
  const m = /^(\d{4})-(\d{2})$/.exec(month);
  if (!m) return month;
  return new Date(Date.UTC(Number(m[1]), Number(m[2]) - 1, 15)).toLocaleString("en-US", { month: "short", year: "numeric", timeZone: "UTC" });
}

/** 23 → "11 PM", 0 → "midnight", 12 → "noon". */
export function hourLabel(h: number): string {
  const n = ((Math.round(h) % 24) + 24) % 24;
  if (n === 0) return "midnight";
  if (n === 12) return "noon";
  return n < 12 ? `${n} AM` : `${n - 12} PM`;
}

/** "Tuesday 6:10 AM" in `tz`. */
export function formatWeekdayTime(utc: string, tz: string): string {
  return fmt(tz, { weekday: "long", hour: "numeric", minute: "2-digit" }).format(new Date(utc));
}

/** "Sat, Mar 8, 2025, 10:41 PM" in `tz` (voice notes in the review). */
export function formatWeekdayDateTime(utc: string, tz: string): string {
  return fmt(tz, { weekday: "short", year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(new Date(utc));
}

/** "Mar 14" in `tz` (for source chips). */
export function formatShortDate(utc: string, tz: string): string {
  return fmt(tz, { month: "short", day: "numeric" }).format(new Date(utc));
}
