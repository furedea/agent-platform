import { fc, test } from "@fast-check/vitest";
import { target } from "../tests/fixtures.ts";
import { classify, decide, type Check, type Pull } from "./ci_failure.ts";

const head = "a".repeat(40);
const branch = "feat/issue-7";
const pass: Check = { name: "test", state: "success" };
const code: Check = { name: "test", state: "implementation", run: 10, job: 5 };
const infra: Check = { ...code, state: "infra" };
const pull: Pull = {
  branch,
  head,
  repository: target.repository,
  commit: head,
  open: true,
  conflict: false,
  unresolved: false,
  incomplete: false,
  checks: [pass],
};
const inspect = (checks: readonly Check[], repairs: readonly string[] = [], rerun?: number) =>
  decide(target, { ...pull, checks }, { branch, head }, repairs, rerun);

it("only accepts a complete current green result", () => {
  expect(inspect([pass])).toEqual({ kind: "passed" });
});
it.each([
  [{ branch: "renovate/dependency" }, "renovate"],
  [{ branch: "other" }, "wrong_branch"],
  [{ repository: "fork/widget" }, "wrong_branch"],
  [{ head: "b".repeat(40) }, "stale_head"],
  [{ commit: "b".repeat(40) }, "stale_head"],
  [{ open: false }, "closed"],
  [{ conflict: true }, "conflict"],
  [{ unresolved: true }, "review"],
  [{ incomplete: true }, "incomplete"],
] as const)("hands off unsafe PRs %#", (change, reason) => {
  expect(decide(target, { ...pull, ...change }, { branch, head }, [])).toEqual({
    kind: "handoff",
    reason,
  });
});
it.each([[], [{ ...pass, name: "other" }], [{ ...pass, state: "pending" }]] satisfies Check[][])(
  "waits for missing, unregistered and pending checks %#",
  (...checks) => {
    expect(inspect(checks)).toEqual({ kind: "wait" });
  },
);
it.each(["permission", "review", "unknown"] as const)(
  "stops on %s even alongside code failures",
  (state) => {
    expect(inspect([code, { name: "lint", state }])).toMatchObject({
      kind: "handoff",
      reason: state,
    });
  },
);
it("attributes a failed aggregate only to concrete underlying failures", () => {
  const aggregate = { name: "all-green", state: "aggregate" } as const;
  expect(inspect([pass, aggregate])).toMatchObject({ kind: "handoff", reason: "unknown" });
  expect(inspect([code, aggregate])).toMatchObject({ kind: "repair", checks: ["test"] });
});
it("never guesses on conflicting or duplicate results", () => {
  expect(inspect([pass, code])).toEqual({ kind: "handoff", reason: "unknown" });
  expect(inspect([code, { ...infra, name: "lint" }])).toMatchObject({ kind: "handoff" });
});
test.prop([fc.integer({ min: 0, max: 12 })])(
  "enforces three attempts per check across head changes",
  (n) => {
    const repairs = Array<string>(n).fill("test");
    expect(inspect([code], repairs)).toMatchObject(
      n < 3 ? { kind: "repair" } : { kind: "handoff", reason: "repair_limit" },
    );
    expect(inspect([pass, { ...code, name: "lint" }], repairs)).toMatchObject({
      kind: "repair",
      checks: ["lint"],
    });
  },
);
it("counts all failing checks and stops when any one is exhausted", () => {
  const both = [code, { ...code, name: "lint" }];
  expect(inspect(both)).toMatchObject({ kind: "repair", checks: ["test", "lint"] });
  expect(inspect(both, ["lint", "lint", "lint"])).toMatchObject({ reason: "repair_limit" });
});
it("reruns infrastructure once and waits for the old failed job to be replaced", () => {
  expect(inspect([infra])).toEqual({ kind: "rerun", run: 10, job: 5 });
  expect(inspect([infra], [], 5)).toEqual({ kind: "wait" });
  expect(inspect([{ ...infra, job: 6 }], [], 5)).toMatchObject({ reason: "rerun_limit" });
});
it.each([
  ["test", "error[E0277]: trait bound is not satisfied", "implementation"],
  ["test", "test result: FAILED. 3 passed", "implementation"],
  ["test", "src/index.ts(2,5): error TS2322: type mismatch", "implementation"],
  ["test", "The runner has lost communication with the server", "infra"],
  ["test", "HTTP 503 Service Unavailable", "infra"],
  ["test", "permission denied\ntest result: FAILED", "permission"],
  ["test", "Request failed with HTTP 403", "permission"],
  ["test", "mysterious error", "unknown"],
  ["unknown", "test result: FAILED", "unknown"],
  ["review-gate", "test result: FAILED", "review"],
  ["codex-review / review", "review findings", "review"],
  ["all-green", "", "aggregate"],
])("classifies %s evidence %#", (name, log, expected) => {
  expect(classify(target, name, log)).toBe(expected);
});

it("only matches Renovate at the branch prefix", () => {
  expect(
    decide(target, { ...pull, branch: "feat/renovate/docs" }, { branch, head }, []),
  ).toMatchObject({ reason: "wrong_branch" });
});
it("waits for every required check and for pending optional checks", () => {
  expect(
    decide({ ...target, required_checks: ["test", "lint"] }, pull, { branch, head }, []),
  ).toEqual({ kind: "wait" });
  expect(inspect([pass, { name: "other", state: "pending" }])).toEqual({ kind: "wait" });
});
it("counts repair attempts separately on interleaved failures", () => {
  expect(inspect([code], ["test", "lint", "test", "lint", "lint"])).toMatchObject({
    kind: "repair",
  });
  expect(inspect([code], ["test", "test", "lint", "test"])).toMatchObject({
    reason: "repair_limit",
  });
});
it("rejects multiple transient jobs or missing identifiers", () => {
  expect(inspect([infra, { ...infra, name: "lint" }])).toMatchObject({ reason: "unknown" });
  expect(inspect([{ ...infra, run: 0 }])).toMatchObject({ reason: "unknown" });
  expect(inspect([{ ...infra, job: 0 }])).toMatchObject({ reason: "unknown" });
});
it("recognizes a failed Vitest file", () => {
  expect(classify(target, "test", "FAIL   widget.test.ts")).toBe("implementation");
});

it("waits for the rerun when the old job has already lost its failure logs", () => {
  const obsolete = { ...infra, state: "unknown" } as const;
  expect(inspect([obsolete], [], 5)).toEqual({ kind: "wait" });
  expect(inspect([obsolete], [], 6)).toMatchObject({ kind: "handoff", reason: "unknown" });
  expect(inspect([obsolete, { name: "other", state: "permission" }], [], 5)).toMatchObject({
    reason: "permission",
  });
  expect(inspect([obsolete, { name: "other", state: "unknown" }], [], 5)).toMatchObject({
    reason: "unknown",
  });
});
