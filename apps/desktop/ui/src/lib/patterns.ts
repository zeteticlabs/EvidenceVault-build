/**
 * Patterns in the messages: the nine categories and the fixed words around them
 * (docs/OVERNIGHT.md section 4.1, copied verbatim from `case_review::PATTERN_CATEGORIES`).
 * Our own wording, informed by the power-and-control categories domestic-violence advocates
 * use, applied to both parents the same way.
 */
import type { PatternCategory, PatternCategoryId } from "../ipc-types.ts";
import { TAG_PRESETS } from "./words.ts";

/** All nine, in table order. */
export const PATTERN_CATEGORIES: readonly PatternCategory[] = [
  {
    id: "Threats",
    name: "Threats",
    description: "Messages that threaten the children, custody, money or someone's safety.",
    tag: "Threats",
  },
  {
    id: "Insults",
    name: "Insults and name-calling",
    description: "Messages that call someone names or put them down.",
    tag: "Insults and name-calling",
  },
  {
    id: "Controlling",
    name: "Controlling demands",
    description: "Messages that tell the other parent where to go, who to see, how to spend money or how the schedule must be.",
    tag: "Controlling demands",
  },
  {
    id: "Monitoring",
    name: "Checking up and tracking",
    description: "Messages that keep checking where someone is or who they are with, or show they are being watched or tracked.",
    tag: "Checking up and tracking",
  },
  {
    id: "ChildrenKeptAway",
    name: "Keeping the children away",
    description: "Messages about keeping the children from the other parent or breaking the agreed schedule.",
    tag: "Keeping the children away",
  },
  {
    id: "ThroughTheChildren",
    name: "Running the other parent down through the children",
    description: "Messages that put the other parent down to the children, or use the children to pass on messages or pressure.",
    tag: "Running the other parent down through the children",
  },
  {
    id: "DenyingTheRecord",
    name: "Denying what the record shows",
    description: "Messages that deny something the other messages show was said or happened.",
    tag: "Denying what the record shows",
  },
  {
    id: "BlameShifting",
    name: "Blaming the other parent",
    description: "Messages that put the blame for a problem on the other parent instead of dealing with it.",
    tag: "Blaming the other parent",
  },
  {
    id: "AffectionAfterConflict",
    name: "Sudden affection after a conflict",
    description: "Messages with intense affection, apologies or big promises soon after an argument (the cycle people call love bombing).",
    tag: "Sudden affection after a conflict",
  },
];

/**
 * The tag "Keep for my lawyer" puts on her own messages (Rust `case_review::OWN_KEEP_TAG`): her
 * own words never get a category name.
 */
export const OWN_KEEP_TAG = "For my lawyer";

/**
 * Every tag "Keep this" can add: the nine category names (each tag is its category's name, so
 * Patterns, the tag list and the exhibit use the same words) and "For my lawyer". The tag
 * picker lists them after the presets.
 */
export const PATTERN_TAGS: readonly string[] = [
  ...PATTERN_CATEGORIES.map((c) => c.tag).filter((t) => !(TAG_PRESETS as readonly string[]).includes(t)),
  OWN_KEEP_TAG,
];

/** Every category id, in table order. */
export const PATTERN_IDS: readonly PatternCategoryId[] = PATTERN_CATEGORIES.map((c) => c.id);

/** The category for an id. */
export function categoryOf(id: PatternCategoryId): PatternCategory {
  return PATTERN_CATEGORIES.find((c) => c.id === id) ?? (PATTERN_CATEGORIES[0] as PatternCategory);
}

/** A record with every category at 0. */
export function zeroCounts(): Record<PatternCategoryId, number> {
  return Object.fromEntries(PATTERN_IDS.map((id) => [id, 0])) as Record<PatternCategoryId, number>;
}

/** Fixed words (docs/OVERNIGHT.md section 4.1). */
export const PATTERN_WORDS = {
  intro: "These describe what the messages say. Whether they amount to abuse or anything else is for the court to decide.",
  caution:
    "The AI helper picked these out, and it can get things wrong: it can miss sarcasm or jokes. Treat this list as a starting point. Nothing is tagged until you press Keep this.",
  people:
    "Talk these through with your lawyer. A domestic violence advocate can also help: call 1-800-799-7233 or text START to 88788.",
  ownMessages: "Your lawyer should see these too.",
  counted: "Counted by the app, not the AI helper.",
} as const;
