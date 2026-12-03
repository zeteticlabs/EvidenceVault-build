/**
 * Her place in the morning review, kept while she checks a source in the timeline: which
 * sections were open, which lists were showing all their items, and how far down she was.
 * "Back to your review" on the timeline brings her straight back to it. Cleared when the case
 * locks.
 */
import type { ReviewSection } from "../ipc-types.ts";

interface Place {
  open: Set<ReviewSection>;
  expanded: Set<string>;
  scrollTop: number;
  /** Set when she opened the timeline from the review; the timeline then offers the way back. */
  cameFromReview: boolean;
}

const place: Place = { open: new Set(), expanded: new Set(), scrollTop: 0, cameFromReview: false };

export function reviewPlace(): Readonly<Place> {
  return place;
}

export function rememberOpen(open: Set<ReviewSection>): void {
  place.open = new Set(open);
}

export function rememberExpanded(key: string, on: boolean): void {
  if (on) place.expanded.add(key);
  else place.expanded.delete(key);
}

export function rememberScroll(top: number): void {
  place.scrollTop = top;
}

export function setCameFromReview(on: boolean): void {
  place.cameFromReview = on;
}

/** Forgets everything (a new review, or the case locked). */
export function forgetReviewPlace(): void {
  place.open = new Set();
  place.expanded = new Set();
  place.scrollTop = 0;
  place.cameFromReview = false;
}
