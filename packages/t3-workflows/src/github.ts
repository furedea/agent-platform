import { approvalGate, classify, type Check, type Finding, type Pull } from "./ci_failure.ts";
import {
  command,
  Logs,
  PullRequest,
  queries,
  read,
  reviewThread,
  type Command,
  type Context,
} from "./github_api.ts";
import { eligible, Issue, type Policy, type Target } from "./issue_guard.ts";

const page = Schema.Struct({
  nodes: Schema.Array(Issue),
  pageInfo: Schema.Struct({ hasNextPage: Schema.Boolean, endCursor: Schema.NullOr(Schema.String) }),
});

export const Prepared = Schema.Struct({ base: Schema.String, issue: Issue });

function review(pr: typeof PullRequest.Type): Pull["review"] {
  if (pr.reviewDecision === "CHANGES_REQUESTED") return "blocked";
  const findings: Finding[] = [];
  let optional = false;
  for (const node of pr.reviewThreads.nodes) {
    const decoded = reviewThread(node);
    if (Option.isNone(decoded)) return "blocked";
    const thread = decoded.value;
    if (thread.isResolved) continue;
    const { id: threadId, path, line, comments } = thread;
    for (const comment of comments.nodes) {
      // GitHub can remap commit to the new head even when the finding predates it.
      if (comment.originalCommit.oid !== pr.headRefOid || comment.commit.oid !== pr.headRefOid)
        return "blocked";
      const excerpt = comment.body
        .replace(/[\p{Cc}\p{Cf}\p{Z}]+/gu, " ")
        .trim()
        .slice(0, 500);
      if (!excerpt) return "blocked";
      if (/^[*![]*P3\b/i.test(excerpt.replaceAll("<sub>", ""))) {
        optional = true;
        continue;
      }
      findings.push({ threadId, path, line, reviewer: comment.author.login, excerpt });
    }
  }
  return optional && !findings.length ? "optional" : findings;
}

export function github(run: Command = command) {
  async function scan(policy: Policy, target: Target) {
    const issues: number[] = [];
    let cursor: string | null = null;
    for (;;) {
      const data = await read(run, target, queries.scan, cursor);
      const { nodes, pageInfo } = Schema.decodeUnknownSync(page)(data.issues);
      for (const issue of nodes) if (eligible(policy, target, issue)) issues.push(issue.number);
      if (!pageInfo.hasNextPage) break;
      if (!pageInfo.endCursor || pageInfo.endCursor === cursor) throw new Error("incomplete");
      cursor = pageInfo.endCursor;
    }
    return [...new Set(issues)];
  }

  async function prepare(policy: Policy, target: Target, number: number) {
    const origin = await run("git", ["-C", target.project, "remote", "get-url", "origin"]);
    if (
      !["https://github.com/", "git@github.com:", "ssh://git@github.com/"].some(
        (prefix) =>
          origin === prefix + target.repository || origin === prefix + target.repository + ".git",
      )
    )
      throw new Error("repository_mismatch");
    const data = await read(run, target, queries.prepare, number);
    const issue = Schema.decodeUnknownSync(Issue)(data.issue);
    if (issue.number !== number || !eligible(policy, target, issue)) throw new Error("ineligible");
    const base = Schema.decodeUnknownSync(Schema.Struct({ name: Schema.NonEmptyString }))(
      data.defaultBranchRef,
    ).name;
    return { base, issue };
  }

  async function inspect(target: Target, number: number, rerunJob?: number): Promise<Pull> {
    const data = await read(run, target, queries.inspect, number);
    const pr = Schema.decodeUnknownSync(PullRequest)(data.pullRequest);
    const { commit } = pr.commits.nodes[0];
    const feedback = review(pr);
    const contexts = commit.statusCheckRollup?.contexts;
    // The gate posts a separate verdict status just before its own job finishes.
    const gatePendingOrFailed = contexts?.nodes.some(
      (job) =>
        job.__typename === "CheckRun" &&
        job.name === approvalGate &&
        (job.status !== "COMPLETED" || job.conclusion === "FAILURE"),
    );
    const logs = new Map<number, typeof Logs.Type>();
    async function check(context: Context): Promise<Check> {
      if (context.__typename === "StatusContext") {
        const { context: name, state } = context;
        if (state === "SUCCESS") return { name, state: "success" };
        if (state === "PENDING") return { name, state: "pending" };
        if (state === "FAILURE" && name === "auto-merge / reason" && gatePendingOrFailed)
          return { name, state: "aggregate" };
        return { name, state: "unknown" };
      }
      const { name, status, conclusion, databaseId: job } = context;
      if (status !== "COMPLETED") return { name, state: "pending" };
      if (conclusion === "SUCCESS") return { name, state: "success" };
      if (conclusion === "ACTION_REQUIRED") return { name, state: "permission" };
      if (conclusion !== "FAILURE") return { name, state: "unknown" };
      // During a rerun the rollup may still show a failed job whose logs have disappeared.
      if (job === rerunJob) return { name, state: "unknown", job };
      const id = context.checkSuite?.workflowRun?.databaseId;
      const category = classify(target, name, "");
      if (category !== "unknown" || !id || !job) return { name, state: category };
      let record = logs.get(id);
      if (!record) {
        const raw = await run("gh-gw", [
          "--json",
          "run",
          "logs",
          "--repo",
          target.repository,
          "--run-id",
          String(id),
        ]);
        record = Schema.decodeUnknownSync(Logs)(raw);
        logs.set(id, record);
      }
      const evidence = record.result.logs.find((entry) => entry.job_id === job)?.log ?? "";
      return { name, state: classify(target, name, evidence), run: id, job };
    }
    const checks: Check[] = [];
    if (feedback !== "blocked") {
      for (const context of contexts?.nodes ?? []) checks.push(await check(context));
    }
    if (pr.mergeable === "UNKNOWN") checks.push({ name: "mergeability", state: "pending" });
    return {
      head: pr.headRefOid,
      branch: pr.headRefName,
      repository: pr.headRepository.nameWithOwner,
      commit: commit.oid,
      open: pr.state === "OPEN",
      conflict: pr.mergeable === "CONFLICTING",
      incomplete: pr.reviewThreads.pageInfo.hasNextPage || !!contexts?.pageInfo.hasNextPage,
      review: feedback,
      checks,
    };
  }

  async function rerun(target: Target, id: number) {
    await run("gh-gw", [
      "run",
      "rerun-failed",
      "--repo",
      target.repository,
      "--run-id",
      String(id),
    ]);
  }
  return { scan, prepare, inspect, rerun };
}
