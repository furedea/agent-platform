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

export interface Pull extends Revision {
  readonly repository: string;
  readonly commit: string;
  readonly open: boolean;
  readonly conflict: boolean;
  readonly unresolved: boolean;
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
  | "rerun_limit";
const handoff = (reason: Reason) => ({ kind: "handoff", reason }) as const;

export function decide(
  target: Target,
  pull: Pull,
  expected: Revision,
  repairs: readonly string[],
  rerunJob?: number,
) {
  if (/^renovate\//i.test(pull.branch)) return handoff("renovate");
  if (pull.repository !== target.repository || pull.branch !== expected.branch)
    return handoff("wrong_branch");
  if (pull.head !== expected.head || pull.commit !== expected.head) return handoff("stale_head");
  if (!pull.open) return handoff("closed");
  if (pull.conflict) return handoff("conflict");
  if (pull.unresolved) return handoff("review");
  if (pull.incomplete) return handoff("incomplete");

  const { checks } = pull;
  const names = new Set(checks.map((check) => check.name));
  if (names.size !== checks.length) return handoff("unknown");
  for (const reason of ["permission", "review"] as const) {
    if (checks.some((check) => check.state === reason)) return handoff(reason);
  }
  const obsolete = (check: Check) => rerunJob !== undefined && check.job === rerunJob;
  if (checks.some((check) => check.state === "unknown" && !obsolete(check)))
    return handoff("unknown");
  if (
    target.required_checks.some((name) => !names.has(name)) ||
    checks.some((check) => check.state === "pending" || obsolete(check))
  ) {
    return { kind: "wait" } as const;
  }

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
  if (failing.length) {
    if (failing.some((name) => repairs.filter((previous) => previous === name).length >= 3)) {
      return handoff("repair_limit");
    }
    return { kind: "repair", checks: failing } as const;
  }
  return checks.every((check) => check.state === "success")
    ? ({ kind: "passed" } as const)
    : handoff("unknown");
}
