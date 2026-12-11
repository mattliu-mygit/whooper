import type { Review, SessionFinding, SessionsRecord, Shown } from "./protocol";

// A review with several sessions of its agent (src/sessions.rs): the words each draft comment gets for
// which sessions found it and whether one disputed it, and the review as the session switch shows it.

/** Which sessions found the comment id, from sessions.json, or undefined for a review with one session. */
export function sessionEntry(record: SessionsRecord | null | undefined, id: string): SessionFinding | undefined {
  return record?.findings[id] ?? record?.dropped[id];
}

/** "found by both", "found by all 3", or "found by 1 of 2", for a comment of a review with several sessions. */
export function foundByText(record: SessionsRecord, entry: SessionFinding): string {
  const found = entry.found_by.length;
  if (found < record.of) return `found by ${found} of ${record.of}`;
  return record.of === 2 ? "found by both" : `found by all ${record.of}`;
}

/** What the comment's card says of a dispute: who left it out and why, and what settled it. */
export function disputeText(entry: SessionFinding): string | null {
  const d = entry.disputed;
  if (!d) return null;
  const left = `Session ${d.dropped_by} left it out: ${d.drop_reason ?? "no reason given"}.`;
  const check = d.check;
  if (!check) return `${left} The check didn't finish.`;
  const by = check.by === "evidence" ? `Session ${entry.found_by[0]}'s own probe shows it` : "The check";
  if (check.valid === null) return `${left} The check couldn't tell: ${check.evidence}`;
  if (check.by === "evidence") return `${left} ${by}: ${check.evidence}`;
  return `${left} ${by} found it ${check.valid ? "holds" : "doesn't hold"}: ${check.evidence}`;
}

/** The review with session n's overview, examples, and places in place of the session shown's, for the
 * session switch; the comments, the diff, and everything else stay the merged review's. A session
 * without an overview, or the session shown, gives the review as it is. */
export function withSession(review: Review, shown: Shown, n: number | undefined): Review {
  const record = shown.sessions ?? null;
  const base = { ...review, sessions: record, session: record?.shown };
  const other = record?.sessions.find((s) => s.n === n && n !== record.shown);
  if (!record || !other?.overview) return base;
  return {
    ...base,
    session: other.n,
    overview: other.overview,
    overview_problems: other.overview_problems ?? [],
    overview_dropped: null,
    examples: other.examples ?? null,
    places_patch: other.places_patch ?? null,
  };
}
