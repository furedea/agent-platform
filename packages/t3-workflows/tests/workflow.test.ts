import { issue, policy, target } from "./fixtures.ts";
import { register } from "../src/workflow.ts";
import type { github } from "../src/github.ts";

const payload = { repository: target.repository, number: issue.number };
const url = "https://github.com/example/widget/pull/42";
type Host = ReturnType<typeof github>;
type Check = import("../src/ci_failure.ts").Check;
const repair = { name: "test", state: "implementation" } as const;
const rerun = { name: "test", state: "infra", run: 123, job: 7 } as const;
const pass = { name: "test", state: "success" } as const;

// Simulate T3's durable named steps, shared transactional store and idempotent start.
function harness(decisions: Check[], heads = ["a", "b", "c", "d"], reportUrl = url) {
  const store = new Map<string, string>();
  const steps = new Map<string, unknown>();
  const starts = new Set<string>();
  const calls: Record<string, unknown>[] = [];
  const reruns: number[] = [];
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
        _options: unknown,
        effect: import("effect/Effect").Effect<unknown, unknown>,
      ) => once(name, effect),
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
                status: "published",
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
      return {
        head,
        commit: head,
        branch: "feat/issue-7",
        repository: target.repository,
        open: true,
        unresolved: false,
        conflict: false,
        incomplete: false,
        checks: [decisions.shift() ?? { name: "test", state: "pending" }],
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
  return { execute, calls, reruns, starts, limit, steps, host };
}
afterEach(() => vi.unstubAllGlobals());
it("uses stable dispatch keys, a concurrency bound and one worker across restart and manual duplicate", async () => {
  const h = harness([{ name: "test", state: "pending" }, pass]);
  await h.execute("issue_to_pr_scan", "tick1");
  await h.execute("issue_to_pr_scan", "tick2");
  expect(h.starts.size).toBe(1);
  expect(h.limit).toBe(2);
  const outcome = await h.execute();
  expect(outcome).toMatchObject({ url, head: "a".repeat(40), threadId: "worker" });
  expect(await h.execute()).toEqual(outcome);
  expect(await h.execute("issue_to_pr", "duplicate")).toMatchObject({ reason: "duplicate" });
  expect(h.calls).toHaveLength(1);
  expect(h.calls[0]).toMatchObject({
    project: target.project,
    workspace: {
      type: "worktree",
      baseRef: "origin/trunk",
      startFromOrigin: true,
      branch: "feat/issue-7",
    },
    model: { model: "model", instanceId: "provider" },
  });
});
it("repairs three times on the original thread and never spends a fourth attempt", async () => {
  const h = harness([repair, repair, repair, repair]);
  expect(await h.execute()).toMatchObject({ reason: "repair_limit", url, threadId: "worker" });
  expect(h.calls).toHaveLength(4);
  for (const call of h.calls.slice(1)) {
    expect(call.thread).toEqual({ threadId: "worker" });
    expect(call.workspace).toBeUndefined();
  }
});
it("refuses to retry unchanged pushes", async () => {
  const h = harness([repair], ["a", "a"]);
  expect(await h.execute()).toMatchObject({ reason: "stale_head" });
});
it("does not resubmit an uncertain gateway write after losing the step receipt", async () => {
  const h = harness([rerun, pass]);
  await h.execute();
  h.steps.delete("first/rerun");
  expect(await h.execute()).toMatchObject({ reason: "rerun_limit" });
  expect(h.reruns).toEqual([123]);
  expect(h.calls).toHaveLength(1);
});
it("stops on revoked authorization before starting an agent", async () => {
  const h = harness([]);
  h.host.prepare = async () => {
    throw new Error("ineligible");
  };
  expect(await h.execute()).toMatchObject({ reason: "ineligible" });
  expect(h.calls).toEqual([]);
});

it.each(["HTTP 502", "ETIMEDOUT", "HTTP 503"])(
  "recovers one transient read failure (%s) without spending a worker attempt",
  async (error) => {
    const h = harness([pass]);
    const prepare = h.host.prepare;
    let tries = 0;
    h.host.prepare = (...args) => {
      if (++tries === 1) return Promise.reject(new Error(error));
      return prepare(...args);
    };
    expect(await h.execute()).toMatchObject({ status: "passed" });
    expect(tries).toBe(2);
    expect(h.calls).toHaveLength(1);
  },
);
it.each([
  ["HTTP 503", 2, "transient"],
  ["HTTP 403", 1, "permission"],
  ["unknown", 1, "unknown"],
] as const)("bounds read retries for %s", async (message, expected, reason) => {
  const h = harness([]);
  let tries = 0;
  h.host.inspect = async () => {
    tries++;
    throw new Error(message);
  };
  expect(await h.execute()).toMatchObject({ reason });
  expect(tries).toBe(expected);
  expect(h.calls).toHaveLength(1);
});
it("does not retry a transient failure sending a rerun", async () => {
  const h = harness([rerun]);
  let sends = 0;
  h.host.rerun = async () => {
    sends++;
    throw new Error("HTTP 502");
  };
  expect(await h.execute()).toMatchObject({ reason: "transient" });
  expect(sends).toBe(1);
});

it("forwards the superseded job and handles a delayed rollup without extra AI calls", async () => {
  const h = harness([rerun, { ...rerun, state: "unknown" }, pass]);
  const inspect = h.host.inspect;
  const previous: (number | undefined)[] = [];
  h.host.inspect = (...args) => {
    previous.push(args[2]);
    return inspect(...args);
  };
  expect(await h.execute()).toMatchObject({ status: "passed" });
  expect(previous).toEqual([undefined, 7, 7]);
  expect(h.reruns).toEqual([123]);
  expect(h.calls).toHaveLength(1);
});

it.each([
  [url.replace("example/", "fork/"), "a"],
  [url.replace("42", "unknown"), "a"],
  [url.replace("42", "0"), "a"],
  [url.replace("42", "1.5"), "a"],
  [url.replace("42", "0042"), "a"],
  [url, "g"],
  [url, "ab"],
  [url, ""],
])("rejects an invalid report before inspecting or touching any PR %#", async (reported, head) => {
  const h = harness([repair], [head], reported);
  const inspect = vi.spyOn(h.host, "inspect");
  expect(await h.execute()).toMatchObject({ reason: "invalid_report", threadId: "worker" });
  expect(inspect).not.toHaveBeenCalled();
  expect(h.calls).toHaveLength(1);
  expect(h.reruns).toEqual([]);
});

describe.each([repair, rerun])("reauthorizes before acting on $state failure", (check) => {
  it.each(["body", "title", "base", "ineligible"])("stops if %s changes", async (change) => {
    const h = harness([check]);
    let calls = 0;
    h.host.prepare = async () => {
      if (++calls === 1) return { issue, base: "trunk" };
      if (change === "ineligible") throw new Error("ineligible");
      if (change === "base") return { issue, base: "new-base" };
      return { issue: { ...issue, [change]: "changed" }, base: "trunk" };
    };
    expect(await h.execute()).toMatchObject({
      reason: change === "ineligible" ? "ineligible" : "issue_changed",
      url,
    });
    expect(h.calls).toHaveLength(1);
    expect(h.reruns).toEqual([]);
  });
});
it("accepts its own durable claim when only the step receipt is missing", async () => {
  const h = harness([pass]);
  const result = await h.execute();
  h.steps.delete("first/claim");
  expect(await h.execute()).toEqual(result);
  expect(h.calls).toHaveLength(1);
});

it("accepts the first PR of a repository", async () => {
  const first = url.replace("42", "1");
  const h = harness([pass], ["a"], first);
  expect(await h.execute()).toMatchObject({ url: first, status: "passed" });
});
it("does not reuse an earlier repair's authorization after a later revocation", async () => {
  const h = harness([repair, repair]);
  let calls = 0;
  h.host.prepare = async () => {
    if (++calls > 2) throw new Error("ineligible");
    return { issue, base: "trunk" };
  };
  expect(await h.execute()).toMatchObject({ reason: "ineligible", repairs: ["test"] });
  expect(h.calls).toHaveLength(2);
});
