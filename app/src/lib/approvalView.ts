/** What the service lists for a request: one of its four states, or `gone` once the request left the list. */
export type Listed = "waiting" | "answered" | "taken" | "failed" | "gone";

/** What the approval dialog shows; each is told from what the service lists and whether this Mac's own Approve was accepted, and from nothing else. */
export type ApprovalView =
  /** The words, Approve, Deny and Later. */
  | "words"
  /** This Mac's answer was accepted and the new Mac has not confirmed it yet. */
  | "sent"
  /** Somebody answered, which may or may not have been this Mac, or another typing cost a try: waiting for the new Mac to confirm it. */
  | "answered"
  /** The new Mac took the request that this Mac answered. */
  | "approved"
  /** The new Mac took a request whose answer is not known to be this Mac's own. */
  | "taken"
  /** The fifth wrong try ended the request. */
  | "failed"
  /** The request left the list: nothing tells whether it was denied, ran out of time, or the new Mac stopped asking or used the 24 words. */
  | "gone";

/** The views that do not change once seen: a later reading of the list never takes them back. */
export const FINAL_VIEWS: readonly ApprovalView[] = ["approved", "taken", "failed", "gone"];

/** Decides what the dialog shows. `answeredHere` is what the service lists: whether this session of this Mac answered the request. */
export function approvalView(listed: Listed, answeredHere: boolean): ApprovalView {
  if (listed === "failed") return "failed";
  if (listed === "gone") return "gone";
  if (listed === "taken") return answeredHere ? "approved" : "taken";
  if (listed === "answered") return answeredHere ? "sent" : "answered";
  // A request listed as waiting is waiting for words, whatever an older reading said of the answer.
  return "words";
}
