import { classify, type Check, type Pull } from "./ci_failure.ts";
import {
  command,
  Logs,
  PullRequest,
  queries,
  read,
  type Command,
  type Context,
} from "./github_api.ts";
import { eligible, Issue, type Policy, type Target } from "./issue_guard.ts";

const page = Schema.Struct({
  nodes: Schema.Array(Issue),
  pageInfo: Schema.Struct({ hasNextPage: Schema.Boolean, endCursor: Schema.NullOr(Schema.String) }),
});

export const Prepared = Schema.Struct({ base: Schema.String, issue: Issue });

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
    const contexts = commit.statusCheckRollup?.contexts;
    const logs = new Map<number, typeof Logs.Type>();
    async function check(context: Context): Promise<Check> {
      if (context.__typename === "StatusContext") {
        return {
          name: context.context,
          state:
            context.state === "SUCCESS"
              ? "success"
              : context.state === "PENDING"
                ? "pending"
                : "unknown",
        };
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
    for (const context of contexts?.nodes ?? []) checks.push(await check(context));
    if (pr.mergeable === "UNKNOWN") checks.push({ name: "mergeability", state: "pending" });
    return {
      head: pr.headRefOid,
      branch: pr.headRefName,
      repository: pr.headRepository.nameWithOwner,
      commit: commit.oid,
      open: pr.state === "OPEN",
      conflict: pr.mergeable === "CONFLICTING",
      incomplete: pr.reviewThreads.pageInfo.hasNextPage || !!contexts?.pageInfo.hasNextPage,
      unresolved:
        pr.reviewDecision === "CHANGES_REQUESTED" ||
        pr.reviewThreads.nodes.some((thread) => !thread.isResolved),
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
