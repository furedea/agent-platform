import { decide, ReviewRepair } from "./ci_failure.ts";
import { implement, repair, repairReview } from "./brief.ts";
import { Prepared, type github } from "./github.ts";
import { issueKey, selectTarget, type Policy, type Target } from "./issue_guard.ts";

const Request = Schema.Struct({
  repository: Schema.String,
  number: Schema.Int.check(Schema.isGreaterThan(0)),
});
const Report = Schema.Struct({
  status: Schema.Literals(["published", "permission", "conflict", "review", "renovate", "unknown"]),
  url: Schema.String,
  head: Schema.String,
});
const Decision = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("handoff"), reason: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("wait") }),
  Schema.Struct({ kind: Schema.Literal("passed") }),
  Schema.Struct({ kind: Schema.Literal("repair"), checks: Schema.Array(Schema.String) }),
  ReviewRepair,
  Schema.Struct({ kind: Schema.Literal("rerun"), run: Schema.Int, job: Schema.Int }),
]);
const retry = { times: 0 };
type Host = ReturnType<typeof github>;

function failure(error: unknown) {
  const message = String(error);
  if (/permission|denied|HTTP (401|403)|forbidden|not accessible|unauthorized/i.test(message))
    return "permission";
  if (/ineligible|repository_mismatch/.test(message)) return "ineligible";
  if (
    (error instanceof Error && "killed" in error && error.killed === true) ||
    /transient|HTTP (502|503|504)\b|ETIMEDOUT|ECONNRESET|timed out|timeout/i.test(message)
  )
    return "transient";
  return "unknown";
}

// Retry only transient read failures inside the journaled step. Writes never use this path.
function read<A>(load: () => Promise<A>) {
  return Effect.tryPromise({ try: load, catch: failure }).pipe(
    Effect.retry({ times: 1, while: (reason) => reason === "transient" }),
  );
}

function claim(key: string, id: string, replay: boolean) {
  const entry = T3.store.entry(key, Schema.String);
  return T3.store.transaction(
    Effect.gen(function* () {
      const current = yield* entry.get;
      if (Option.isSome(current)) return replay && current.value === id;
      yield* entry.set(id);
      return true;
    }),
  );
}

function work(policy: Policy, host: Host, request: typeof Request.Type, id: string) {
  return Effect.gen(function* () {
    const { repository, number } = request;
    const key = issueKey(repository, number);
    const stop = (reason: string, details: object = {}) =>
      T3.stop(JSON.stringify({ reason, ...request, ...details }));
    const target = selectTarget(policy, repository);
    if (!target) return yield* stop("ineligible");
    const claimed = yield* T3.step.try(
      "claim",
      { returns: Schema.Boolean, retry },
      claim(key, id, true),
    );
    if (claimed.outcome === "failed") return yield* stop("store");
    if (!claimed.value) return yield* stop("duplicate");

    const prepare = (name: string) =>
      T3.step.try(
        name,
        { returns: Prepared, retry },
        read(() => host.prepare(policy, target, number)),
      );
    const fresh = yield* prepare("authorize");
    if (fresh.outcome === "failed") return yield* stop(failure(fresh.reason));
    const { issue, base } = fresh.value;
    const branch = `feat/issue-${number}`;
    const first = yield* T3.agent.try("implement", {
      returns: Report,
      timeout: "90 minutes",
      brief: implement(issue, base, branch),
      project: target.project,
      issue: { project: target.project, url: issue.url },
      model: {
        instanceId: policy.model.instance_id,
        model: policy.model.name,
        options: policy.model.options,
      },
      workspace: { type: "worktree", branch, baseRef: `origin/${base}`, startFromOrigin: true },
    });
    if (first.outcome === "failed")
      return yield* stop(failure(first.reason), { threadId: first.thread?.threadId });
    const { thread } = first;
    const { url, status } = first.value;
    let { head } = first.value;
    const details = () => ({
      url,
      head,
      threadId: thread.threadId,
      repairs,
      reviewRepairs,
      ...(rerunJob === undefined ? {} : { rerunJob }),
    });
    const repairs: string[] = [];
    let reviewRepairs = 0;
    let rerunJob: number | undefined;
    const sha = /^[0-9a-f]{40}$/;
    if (status !== "published") return yield* stop(status, { threadId: thread.threadId });
    const pr = Number(url.split("/").at(-1));
    if (
      !Number.isSafeInteger(pr) ||
      pr < 1 ||
      url !== `https://github.com/${repository}/pull/${pr}` ||
      !sha.test(head)
    ) {
      return yield* stop("invalid_report", { threadId: thread.threadId });
    }

    // The journal reconstructs the budget and revision on replay. Even registration waits are finite.
    for (let poll = 0; poll < 120; poll++) {
      const result = yield* T3.step.try(
        `checks-${poll}`,
        { returns: Decision, retry },
        read(async () =>
          decide(
            target,
            await host.inspect(target, pr, rerunJob),
            { branch, head },
            repairs,
            rerunJob,
            reviewRepairs,
          ),
        ),
      );
      if (result.outcome === "failed") return yield* stop(failure(result.reason), details());
      const action = result.value;
      if (action.kind === "handoff") return yield* stop(action.reason, details());
      if (action.kind === "passed") return { ...details(), status: "passed" };
      if (action.kind === "wait") {
        yield* T3.sleep(`wait-${poll}`, "1 minute");
        continue;
      }
      const current = yield* prepare(`reauthorize-${poll}`);
      if (current.outcome === "failed") return yield* stop(failure(current.reason), details());
      if (
        current.value.issue.body !== issue.body ||
        current.value.issue.title !== issue.title ||
        current.value.base !== base
      ) {
        return yield* stop("issue_changed", details());
      }
      if (action.kind === "rerun") {
        const sent = yield* rerunOnce(host, target, key, id, action.run);
        if (sent.outcome === "failed") return yield* stop(failure(sent.reason), details());
        if (!sent.value) return yield* stop("rerun_limit", details());
        rerunJob = action.job;
        yield* T3.sleep("wait-rerun", "1 minute");
        continue;
      }
      repairs.push(...action.checks);
      if (action.kind === "review_repair") reviewRepairs++;
      const fixed = yield* T3.agent.try(`repair-${poll}`, {
        thread,
        timeout: "45 minutes",
        returns: Report,
        brief:
          action.kind === "review_repair"
            ? repairReview(url, branch, head, action)
            : repair(url, branch, head, action.checks),
      });
      if (fixed.outcome === "failed") return yield* stop(failure(fixed.reason), details());
      if (fixed.value.status !== "published") return yield* stop(fixed.value.status, details());
      if (fixed.value.url !== url || !sha.test(fixed.value.head) || fixed.value.head === head) {
        return yield* stop("stale_head", details());
      }
      head = fixed.value.head;
    }
    return yield* stop("checks_timeout", details());
  });
}

function rerunOnce(host: Host, target: Target, key: string, id: string, run: number) {
  return T3.step.try(
    "rerun",
    { returns: Schema.Boolean, retry },
    Effect.gen(function* () {
      // Write intent before the non-idempotent call. Even this run must not resend on a lost response.
      if (!(yield* claim(key + "/rerun", id, false))) return false;
      yield* Effect.tryPromise({ try: () => host.rerun(target, run), catch: failure });
      return true;
    }),
  );
}

export function register(policy: Policy, host: Host) {
  const worker = T3.workflow(
    "issue_to_pr",
    {
      version: 1,
      payload: Request,
      concurrency: policy.concurrency,
      resumeAfter: [],
    },
    (payload, run) => work(policy, host, payload, run.id),
  );

  // opened() has a creation cursor. Poll current labels to include labels applied after opening.
  T3.workflow(
    "issue_to_pr_scan",
    {
      version: 1,
      payload: T3.Tick,
      concurrency: 1,
      resumeAfter: [],
      triggers: [T3.every("5 minutes")],
    },
    () =>
      Effect.gen(function* () {
        const failures: string[] = [];
        for (const target of policy.repositories) {
          const { repository } = target;
          if (!selectTarget(policy, repository)) continue;
          const scan = yield* T3.step.try(
            `scan-${repository}`,
            { returns: Schema.Array(Schema.Int), retry },
            read(() => host.scan(policy, target)),
          );
          if (scan.outcome === "failed") {
            failures.push(`${repository}/${failure(scan.reason)}`);
            continue;
          }
          for (const number of scan.value) {
            const key = issueKey(repository, number);
            const started = yield* T3.step.try(
              key,
              { returns: Schema.Struct({ runId: Schema.String }), retry },
              T3.start(worker, { repository, number }, { key }),
            );
            if (started.outcome === "failed") failures.push(key);
          }
        }
        if (failures.length)
          return yield* T3.stop(JSON.stringify({ reason: "scan_failed", failures }));
      }),
  );
}
