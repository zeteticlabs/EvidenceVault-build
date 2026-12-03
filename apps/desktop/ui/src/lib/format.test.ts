import { describe, expect, it } from "vitest";
import {
  cloudSyncedFolder,
  dayKey,
  formatBytes,
  formatDateTime,
  formatDayHeader,
  formatPhone,
  formatRange,
  formatTime,
  formatUtc,
  isValidTimeZone,
  localEndOfDayUtc,
  localToUtc,
  offsetMinutes,
  plural,
  shortHash,
} from "./format.ts";

describe("dates in a time zone", () => {
  it("puts a late-evening UTC instant on the previous local day in Chicago", () => {
    const utc = "2025-03-04T03:30:00Z";
    expect(dayKey(utc, "UTC")).toBe("2025-03-04");
    expect(dayKey(utc, "America/Chicago")).toBe("2025-03-03");
    expect(formatDayHeader(utc, "America/Chicago")).toBe("Monday, March 3, 2025");
  });

  it("formats times with the zone's own clock", () => {
    expect(formatTime("2025-03-04T15:42:00Z", "America/Chicago")).toBe("9:42 AM");
    expect(formatTime("2025-03-04T15:42:00Z", "Asia/Kolkata")).toBe("9:12 PM");
    expect(formatUtc("2025-03-04T15:42:07Z")).toBe("2025-03-04 15:42:07 UTC");
  });

  it("names standard and daylight time correctly across the DST change", () => {
    expect(formatDateTime("2025-03-08T18:00:00Z", "America/Chicago")).toContain("CST");
    expect(formatDateTime("2025-03-10T18:00:00Z", "America/Chicago")).toContain("CDT");
    expect(offsetMinutes("2025-01-15T12:00:00Z", "America/Chicago")).toBe(-360);
    expect(offsetMinutes("2025-07-15T12:00:00Z", "America/Chicago")).toBe(-300);
    expect(offsetMinutes("2025-07-15T12:00:00Z", "Australia/Adelaide")).toBe(570);
  });

  it("turns a local wall-clock date into the right UTC instant on both sides of DST", () => {
    expect(localToUtc("2025-01-15", null, "America/Chicago")).toBe("2025-01-15T06:00:00Z");
    expect(localToUtc("2025-07-15", "09:30", "America/Chicago")).toBe("2025-07-15T14:30:00Z");
    expect(localToUtc("2025-03-09", "12:00", "America/Chicago")).toBe("2025-03-09T17:00:00Z");
    expect(localToUtc("2025-11-02", "00:00", "America/Chicago")).toBe("2025-11-02T05:00:00Z");
    expect(localToUtc("2025-06-01", null, "UTC")).toBe("2025-06-01T00:00:00Z");
    expect(localToUtc("2025-06-01", null, "Pacific/Auckland")).toBe("2025-05-31T12:00:00Z");
  });

  it("rejects impossible dates", () => {
    expect(localToUtc("2025-02-30", null, "UTC")).toBeNull();
    expect(localToUtc("not a date", null, "UTC")).toBeNull();
    expect(localToUtc("2025-02-03", "25:00", "UTC")).toBeNull();
  });

  it("makes an inclusive end of day", () => {
    expect(localEndOfDayUtc("2025-01-15", "America/Chicago")).toBe("2025-01-16T05:59:59Z");
  });

  it("knows valid zones", () => {
    expect(isValidTimeZone("Europe/London")).toBe(true);
    expect(isValidTimeZone("Mars/Olympus")).toBe(false);
  });

  it("describes ranges", () => {
    expect(formatRange("2025-01-10T12:00:00Z", "2026-10-02T12:00:00Z", "UTC")).toBe("Jan 2025 to Oct 2026");
    expect(formatRange("2025-01-10T12:00:00Z", "2025-01-20T12:00:00Z", "UTC")).toBe("Jan 2025");
    expect(formatRange(null, null, "UTC")).toBe("no dates yet");
  });
});

describe("numbers", () => {
  it("formats counts, sizes and hashes", () => {
    expect(plural(1, "message")).toBe("1 message");
    expect(plural(2860, "message")).toBe("2,860 messages");
    expect(plural(3, "person", "people")).toBe("3 people");
    expect(formatBytes(512)).toBe("512 bytes");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(48_000_000)).toBe("46 MB");
    expect(shortHash("a".repeat(64))).toBe("aaaaaaaa…aaaaaaaa");
  });
});

describe("phone numbers", () => {
  it("shows WhatsApp ids as the phone number they are", () => {
    expect(formatPhone("15555550142@s.whatsapp.net")).toBe("+1 (555) 555-0142");
    expect(formatPhone("447700900123@s.whatsapp.net")).toBe("+447700900123");
    expect(formatPhone("123456789012345@lid")).toBe("WhatsApp user (number hidden)");
    expect(formatPhone("riley.coach@example.com")).toBe("riley.coach@example.com");
  });
});

describe("cloudSyncedFolder", () => {
  it("spots OneDrive and suggests a folder beside it", () => {
    expect(cloudSyncedFolder("C:\\Users\\sam\\OneDrive\\Documents")).toEqual({
      service: "OneDrive",
      suggestion: "C:\\Users\\sam\\Evidence Vault cases",
      parent: "C:\\Users\\sam",
    });
    expect(cloudSyncedFolder("C:\\Users\\sam\\OneDrive\\Desktop", "Evidence Vault exhibits")?.suggestion).toBe(
      "C:\\Users\\sam\\Evidence Vault exhibits",
    );
    expect(cloudSyncedFolder("C:\\Users\\sam\\OneDrive - Example Co\\Desktop")?.service).toBe("OneDrive");
    expect(cloudSyncedFolder("/Users/sam/Library/Mobile Documents/com~apple~CloudDocs")?.service).toBe("iCloud Drive");
  });
  it("leaves other folders alone", () => {
    expect(cloudSyncedFolder("C:\\Users\\sam\\Evidence Vault cases")).toBeNull();
    expect(cloudSyncedFolder("/Users/sam/Documents")).toBeNull();
  });
});
