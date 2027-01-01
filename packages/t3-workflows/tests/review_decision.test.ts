import { fc, test } from "@fast-check/vitest";
import { decide, type Check, type Pull } from "../src/ci_failure.ts";
import { target } from "./fixtures.ts";

const head = "a".repeat(40);
const revision = { head, branch: "feat/issue-7" };
const findings = [
  { reviewer: "github-actions", threadId: "PRRT_a", path: "a.ts", line: 6, excerpt: "**P1** Fix" },
  {
    reviewer: "chatgpt-codex-connector",
    threadId: "PRRT_b",
    path: "b.ts",
    line: 8,
    excerpt: "![P2 Badge] Fix",
  },
] as const;
const pass: Check = { name: "test", state: "success" };
const code: Check = { ...pass, state: "implementation" };
const gate: Check = { name: "review-gate / review-gate", state: "review" };
const claude: Check = { name: "claude-review / Claude review", state: "review" };
const codex: Check = { name: "codex-review / Codex review", state: "review" };
const aggregate: Check = { name: "all-green", state: "aggregate" };
const pull: Pull = {
  ...revision,
  repository: target.repository,
  commit: head,
  open: true,
  conflict: false,
  incomplete: false,
  review: findings,
  checks: [pass],
};
const inspect = (checks: Check[], review: Pull["review"] = findings) =>
  decide(target, { ...pull, checks, review }, revision, []);
const handoff = { kind: "handoff", reason: "review" };

it.each([pass, claude, codex, gate])("waits for $name even with actionable feedback", (job) => {
  const checks = [pass, claude, codex, gate].map((c) =>
    c === job ? { ...c, state: "pending" as const } : c,
  );
  expect(inspect(checks)).toEqual({ kind: "wait" });
  expect(inspect(checks, "blocked")).toEqual(handoff);
});
it("waits for registration and late findings before spending a repair", () => {
  expect(inspect([claude])).toEqual({ kind: "wait" });
  expect(inspect([{ ...pass, state: "pending" }, gate], [])).toEqual({ kind: "wait" });
  expect(inspect([{ ...pass, state: "pending" }], "optional")).toEqual({ kind: "wait" });
});
it("combines settled bot and implementation failures in one repair", () => {
  expect(inspect([code, claude, codex, gate, aggregate])).toEqual({
    kind: "review_repair",
    findings,
    checks: ["test"],
    failedReviews: [claude.name, codex.name],
  });
});
it("does not require a failing review job for inline findings", () => {
  expect(inspect([pass])).toEqual({
    kind: "review_repair",
    findings,
    checks: [],
    failedReviews: [],
  });
});
it("never repairs or passes an approval gate by itself", () => {
  expect(inspect([pass, gate], [])).toEqual(handoff);
  expect(inspect([pass, gate])).toMatchObject({ kind: "review_repair", failedReviews: [] });
});
it("does not declare duplicate successful gates a pass", () => {
  const success = { ...gate, state: "success" as const };
  expect(inspect([pass, success, success], [])).toEqual({ kind: "handoff", reason: "unknown" });
});
it.each(["codex-review", "codex-review / review", codex.name])(
  "can repair inline findings when %s has failed",
  (name) => {
    expect(inspect([pass, { ...codex, name }, { ...gate, name: "review-gate" }])).toMatchObject({
      kind: "review_repair",
      findings,
      failedReviews: [name],
    });
  },
);
it.each(["claude-review", "claude-review / review", claude.name])(
  "investigates failed %s even without an inline comment",
  (name) => {
    expect(inspect([pass, { ...claude, name }, aggregate], [])).toEqual({
      kind: "review_repair",
      checks: [],
      findings: [],
      failedReviews: [name],
    });
  },
);
it("does not treat an unavailable Codex review as a finding", () => {
  expect(inspect([pass, codex], [])).toEqual(handoff);
});
it("hands off optional-only unresolved findings", () => {
  expect(inspect([pass], "optional")).toEqual(handoff);
});
it.each([
  "dependency-review",
  "fake-claude-review",
  "claude-review / Decide whether to review",
  "review-gate / other",
])("never treats %s as actionable bot evidence", (name) => {
  expect(inspect([pass, { ...claude, name }])).toEqual(handoff);
});
it.each(["permission", "unknown"] as const)("preserves %s stops", (state) => {
  expect(inspect([{ ...pass, state }, claude])).toEqual({ kind: "handoff", reason: state });
});
it("preserves incomplete, stale and expired CI budget stops", () => {
  expect(decide(target, { ...pull, incomplete: true }, revision, [])).toMatchObject({
    reason: "incomplete",
  });
  expect(decide(target, { ...pull, commit: "old" }, revision, [])).toMatchObject({
    reason: "stale_head",
  });
  expect(
    decide(target, { ...pull, checks: [code] }, revision, ["test", "test", "test"]),
  ).toMatchObject({ reason: "repair_limit" });
});
test.prop([fc.integer({ min: 0, max: 5 })])(
  "bounds review attempts independently of earlier CI fixes",
  (n) => {
    expect(decide(target, pull, revision, ["test", "test", "test"], undefined, n)).toMatchObject(
      n < 2 ? { kind: "review_repair" } : { kind: "handoff", reason: "review_repair_limit" },
    );
    expect(
      decide(target, { ...pull, review: [], checks: [code] }, revision, [], undefined, n),
    ).toMatchObject({ kind: "repair", checks: ["test"] });
  },
);
