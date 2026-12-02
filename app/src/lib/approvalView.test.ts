import { expect, test } from "vitest";
import { approvalView, FINAL_VIEWS, type ApprovalView, type Listed } from "@/lib/approvalView";

/** Every combination of what the service lists and whether it says this Mac answered, with what is shown. */
const TABLE: [Listed, boolean, ApprovalView][] = [
  ["waiting", false, "words"],
  ["waiting", true, "words"], // an older reading's answer does not hold a request the service lists as waiting
  ["answered", false, "answered"],
  ["answered", true, "sent"],
  ["taken", false, "taken"],
  ["taken", true, "approved"],
  ["failed", false, "failed"],
  ["failed", true, "failed"],
  ["gone", false, "gone"],
  ["gone", true, "gone"],
];

test.each(TABLE)("listed %s, accepted here %s shows %s", (listed, here, shown) => {
  expect(approvalView(listed, here)).toBe(shown);
});

test("the table has every combination once", () => {
  const listed: Listed[] = ["waiting", "answered", "taken", "failed", "gone"];
  expect(TABLE).toHaveLength(listed.length * 2);
  expect(new Set(TABLE.map(([state, here]) => `${state}/${here}`)).size).toBe(TABLE.length);
});

test("only a taken request that this Mac answered is called approved, and sent needs this Mac's answer", () => {
  for (const [listed, here, shown] of TABLE) {
    if (shown === "approved") expect([listed, here]).toEqual(["taken", true]);
    if (shown === "sent") expect(here).toBe(true);
    if (!here) expect(shown).not.toBe("sent");
  }
});

test("wrong 24 words cost a try and change nothing the service says of the answer: the view follows answeredHere alone", () => {
  expect(approvalView("answered", true)).toBe("sent");
  expect(approvalView("taken", true)).toBe("approved");
  expect(approvalView("answered", false)).toBe("answered");
});

test("the final views are the ones that never come back", () => {
  expect([...FINAL_VIEWS].sort()).toEqual(["approved", "failed", "gone", "taken"]);
});
