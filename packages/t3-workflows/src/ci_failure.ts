import type { Target } from "./issue_guard.ts";

type Failure = "permission" | "review" | "unknown" | "implementation" | "infra" | "aggregate";
export interface Check {
  readonly name: string;
  readonly state: Failure | "pending" | "success";
  readonly run?: number;
  readonly job?: number;
}

export interface Revision {
  readonly branch: string;
  readonly head: string;
}

export const Reviewer = Schema.Literals([
  "github-actions",
  "github-actions[bot]",
  "chatgpt-codex-connector",
  "chatgpt-codex-connector[bot]",
]);
export const Finding = Schema.Struct({
  threadId: Schema.String,
  path: Schema.String,
  line: Schema.Int,
  reviewer: Reviewer,
  excerpt: Schema.String,
});
export type Finding = typeof Finding.Type;
export const ReviewRepair = Schema.Struct({
  kind: Schema.Literal("review_repair"),
  findings: Schema.Array(Finding),
  checks: Schema.Array(Schema.String),
  failedReviews: Schema.Array(Schema.String),
});
export type ReviewRepair = typeof ReviewRepair.Type;

export interface Pull extends Revision {
  readonly repository: string;
  readonly commit: string;
  readonly open: boolean;
  readonly conflict: boolean;
  readonly review: "blocked" | "optional" | readonly Finding[];
  readonly incomplete: boolean;
  readonly checks: readonly Check[];
}

export function classify(target: Target, name: string, log: string): Failure {
  if (/permission denied|resource not accessible|HTTP (?:401|403)\b|forbidden/i.test(log))
    return "permission";
  if (/review/i.test(name)) return "review";
  if (name === "all-green") return "aggregate";
  if (
    /runner has lost communication|HTTP (?:502|503|504)\b|temporary failure in name resolution|ECONNRESET/i.test(
      log,
    )
  )
    return "infra";
  // A job name alone says nothing about why it failed. Only repair configured jobs.
  if (
    target.implementation_checks.includes(name) &&
    /error\[E\d{4}\]|error TS\d+:|test result: FAILED|AssertionError:|\bFAIL +\S+\.test\.|would reformat|formatting errors found/i.test(
      log,
    )
  ) {
    return "implementation";
  }
  return "unknown";
}

type Reason =
  | "renovate"
  | "wrong_branch"
  | "stale_head"
  | "closed"
  | "conflict"
  | "review"
  | "incomplete"
  | "unknown"
  | "permission"
  | "repair_limit"
  | "review_repair_limit"
  | "rerun_limit";
const handoff = (reason: Reason) => ({ kind: "handoff", reason }) as const;

const claude = new Set([
  "claude-review",
  "claude-review / review",
  "claude-review / Claude review",
]);
const codex = new Set(["codex-review", "codex-review / review", "codex-review / Codex review"]);
export const approvalGate = "review-gate / review-gate";
const gates = new Set(["review-gate", approvalGate]);

export function decide(
  target: Target,
  pull: Pull,
  expected: Revision,
  repairs: readonly string[],
  rerunJob?: number,
  reviewRepairs = 0,
) {
  if (/^renovate\//i.test(pull.branch)) return handoff("renovate");
  if (pull.repository !== target.repository || pull.branch !== expected.branch)
    return handoff("wrong_branch");
  if (pull.head !== expected.head || pull.commit !== expected.head) return handoff("stale_head");
  if (!pull.open) return handoff("closed");
  if (pull.conflict) return handoff("conflict");
  if (pull.review === "blocked") return handoff("review");
  if (pull.incomplete) return handoff("incomplete");

  const { checks } = pull;
  // A submitted review starts a second approval run on the same head. Keep both
  // results for pending and failure checks, but never pass an ambiguous rollup.
  const names = new Set<string>();
  for (const { name } of checks) {
    if (names.has(name) && !gates.has(name)) return handoff("unknown");
    names.add(name);
  }
  if (checks.some((check) => check.state === "permission")) return handoff("permission");
  const reviews = checks.filter((check) => check.state === "review").map((check) => check.name);
  const failedReviews = reviews.filter((name) => !gates.has(name));
  if (failedReviews.some((name) => !claude.has(name) && !codex.has(name))) return handoff("review");
  const obsolete = (check: Check) => rerunJob !== undefined && check.job === rerunJob;
  if (checks.some((check) => check.state === "unknown" && !obsolete(check)))
    return handoff("unknown");
  if (
    target.required_checks.some((name) => !names.has(name)) ||
    checks.some((check) => check.state === "pending" || obsolete(check))
  ) {
    return { kind: "wait" } as const;
  }

  // Approval can fail before either bot finishes. It never supplies repair evidence.
  const findings = pull.review === "optional" ? [] : pull.review;
  const actionable = findings.length > 0 || failedReviews.some((name) => claude.has(name));
  if (!actionable && (reviews.length || pull.review === "optional")) return handoff("review");
  if (!actionable && names.size !== checks.length) return handoff("unknown");
  if (actionable && reviewRepairs >= 2) return handoff("review_repair_limit");

  const infra = checks.filter((check) => check.state === "infra");
  const failing = checks
    .filter((check) => check.state === "implementation")
    .map((check) => check.name);
  if (infra.length > 0) {
    if (rerunJob !== undefined) return handoff("rerun_limit");
    const [failure] = infra;
    if (failing.length || infra.length !== 1 || !failure || !failure.run || !failure.job)
      return handoff("unknown");
    return { kind: "rerun", run: failure.run, job: failure.job } as const;
  }
  if (failing.some((name) => repairs.filter((previous) => previous === name).length >= 3)) {
    return handoff("repair_limit");
  }
  if (actionable)
    return { kind: "review_repair", findings, checks: failing, failedReviews } as const;
  if (failing.length) return { kind: "repair", checks: failing } as const;
  return checks.every((check) => check.state === "success")
    ? ({ kind: "passed" } as const)
    : handoff("unknown");
}
