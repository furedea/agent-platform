import { issue, policy, target } from "./fixtures.ts";
import { register } from "../src/workflow.ts";
import type { github } from "../src/github.ts";
import type { Check, Pull } from "../src/ci_failure.ts";

const payload = { repository: target.repository, number: issue.number };
export const url = "https://github.com/example/widget/pull/42";
type Host = ReturnType<typeof github>;

// Simulate T3's durable named steps, shared transactional store and idempotent start.
export function harness(
  decisions: (Check | Pick<Pull, "review" | "checks">)[],
  heads = ["a", "b", "c", "d"],
  reportUrl = url,
) {
  const store = new Map<string, string>();
  const steps = new Map<string, unknown>();
  const starts = new Set<string>();
  const calls: Record<string, unknown>[] = [];
  const reruns: number[] = [];
  const statuses: string[] = [];
  type Body = (
    request: typeof payload,
    run: { id: string },
  ) => import("effect/Effect").Effect<unknown, string>;
  const bodies = new Map<string, Body>();
  let id = "first";
  let limit = 0;
  let head = "";
  const once = (name: string, effect: import("effect/Effect").Effect<unknown, unknown>) =>
    Effect.gen(function* () {
      const key = id + "/" + name;
      if (!steps.has(key)) {
        const result = yield* Effect.match(effect, {
          onSuccess: (value) => ({ outcome: "done", value }),
          onFailure: (error) => ({ outcome: "failed", reason: String(error) }),
        });
        steps.set(key, result);
      }
      return steps.get(key);
    });
  vi.stubGlobal("T3", {
    Tick: Schema.Struct({ scheduledAt: Schema.String }),
    every: () => ({}),
    workflow(name: string, options: { concurrency: number }, body: Body) {
      if (name === "issue_to_pr") limit = options.concurrency;
      bodies.set(name, body);
      return { name };
    },
    step: {
      try: (
        name: string,
        options: { returns: import("effect/Schema").Decoder<unknown> },
        effect: import("effect/Effect").Effect<unknown, unknown>,
      ) => once(name, Effect.map(effect, Schema.decodeUnknownSync(options.returns))),
    },
    stop: (reason: string) => Effect.fail(reason),
    sleep: () => Effect.void,
    start: (_workflow: unknown, _payload: unknown, options: { key: string }) =>
      Effect.sync(() => {
        starts.add(options.key);
        return { runId: options.key };
      }),
    store: {
      transaction: (effect: unknown) => effect,
      entry: (key: string) => ({
        get: Effect.sync(() => Option.fromNullishOr(store.get(key))),
        set: (value: string) =>
          Effect.sync(() => {
            store.set(key, value);
          }),
      }),
    },
    agent: {
      try: (name: string, options: Record<string, unknown>) =>
        Effect.sync(() => {
          const key = id + "/" + name;
          if (!steps.has(key)) {
            calls.push(options);
            steps.set(key, {
              outcome: "done",
              value: {
                status: statuses.shift() ?? "published",
                url: reportUrl,
                head: (head = heads.shift()?.repeat(40) ?? ""),
              },
              thread: { threadId: "worker" },
            });
          }
          return steps.get(key);
        }),
    },
  });
  const host: Host = {
    scan: async () => [7],
    prepare: async () => ({ issue, base: "trunk" }),
    inspect: async () => {
      const next = decisions.shift() ?? { name: "test", state: "pending" as const };
      return {
        head,
        commit: head,
        branch: "feat/issue-7",
        repository: target.repository,
        open: true,
        conflict: false,
        incomplete: false,
        ...("checks" in next ? next : { review: [], checks: [next] }),
      };
    },
    rerun: async (_, run) => {
      reruns.push(run);
    },
  };
  register(policy, host);
  async function execute(name = "issue_to_pr", runId = "first") {
    id = runId;
    const body = bodies.get(name);
    if (!body) throw new Error("missing workflow");
    return Effect.runPromise(
      Effect.catch(body(payload, { id }), (reason) => Effect.succeed(JSON.parse(reason))),
    );
  }
  return { execute, calls, statuses, reruns, starts, limit, steps, host };
}
