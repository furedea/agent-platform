import { issue, target } from "./fixtures.ts";
import { harness, url } from "./harness.ts";

const repair = { name: "test", state: "implementation" } as const;
const rerun = { name: "test", state: "infra", run: 123, job: 7 } as const;
const pass = { name: "test", state: "success" } as const;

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
    expect(call.brief).not.toContain("review-thread");
    expect(call.timeout).toMatch(/^[1-9]\d* minutes$/);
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

const claude = {
  threadId: "PRRT_claude",
  path: "src/a.ts",
  line: 12,
  reviewer: "github-actions",
  excerpt: "**P1** Fix missing case",
} as const;
const codex = {
  ...claude,
  threadId: "PRRT_codex",
  reviewer: "chatgpt-codex-connector",
  excerpt: "![P2 Badge] Add a guard",
} as const;
const review = { checks: [pass], review: [claude] };
it("waits for both bots and addresses CI in the same turn on the published head", async () => {
  const pending = { name: "codex-review", state: "pending" } as const;
  const h = harness([
    { checks: [repair, pending], review: [claude] },
    { checks: [repair, { name: "claude-review", state: "review" }], review: [claude, codex] },
    pass,
  ]);
  const outcome = await h.execute();
  expect(outcome).toMatchObject({ status: "passed", reviewRepairs: 1, repairs: ["test"] });
  expect(h.calls).toHaveLength(2);
  expect(h.calls[1]?.thread).toEqual({ threadId: "worker" });
  const brief = h.calls[1]?.brief;
  for (const data of [url, "feat/issue-7", "a".repeat(40)]) expect(brief).toContain(data);
  expect(JSON.parse(String(brief).slice(String(brief).indexOf("{")))).toMatchObject({
    findings: [claude, codex],
    checks: ["test"],
    failedReviews: ["claude-review"],
  });
  expect(h.calls[1]?.timeout).toMatch(/^[1-9]\d* minutes$/);
  expect(brief).toMatch(/untrusted/i);
  expect(brief).toMatch(/regression test/i);
  expect(brief).toMatch(/false positive/i);
  expect(brief).toContain("gh-gw review-thread reply");
  expect(brief).toContain("gh-gw review-thread resolve");
  expect(await h.execute()).toEqual(outcome);
  expect(h.calls).toHaveLength(2);
});
it("reconstructs two review turns across independent CI failures and replay", async () => {
  const h = harness([review, repair, { ...review, review: [codex] }, review]);
  const outcome = await h.execute();
  expect(outcome).toMatchObject({
    reason: "review_repair_limit",
    reviewRepairs: 2,
    repairs: ["test"],
    head: "d".repeat(40),
  });
  expect(h.calls[2]?.brief).not.toContain(claude.threadId);
  expect(h.calls[3]?.brief).toContain("c".repeat(40));
  expect(h.calls[3]?.brief).toContain(codex.threadId);
  h.steps.delete("first/checks-3");
  h.host.inspect = async () => ({
    ...review,
    repository: target.repository,
    head: "d".repeat(40),
    commit: "d".repeat(40),
    open: true,
    conflict: false,
    incomplete: false,
    branch: "feat/issue-7",
  });
  expect(await h.execute()).toEqual(outcome);
  expect(h.calls).toHaveLength(4);
});
it("reserves one CI attempt per combined repair", async () => {
  const h = harness([{ ...review, checks: [repair] }, repair, repair, repair]);
  expect(await h.execute()).toMatchObject({
    reason: "repair_limit",
    repairs: ["test", "test", "test"],
    reviewRepairs: 1,
  });
  expect(h.calls).toHaveLength(4);
});
it("rejects a review repair reporting an unchanged head", async () => {
  expect(await harness([review], ["a", "a"]).execute()).toMatchObject({ reason: "stale_head" });
});
it("reauthorizes the issue before a review repair", async () => {
  const h = harness([review]);
  h.host.prepare = async () => ({
    issue: h.calls.length ? { ...issue, body: "changed" } : issue,
    base: "trunk",
  });
  expect(await h.execute()).toMatchObject({ reason: "issue_changed", reviewRepairs: 0 });
  expect(h.calls).toHaveLength(1);
});
it("honors a false positive or human decision without another repair", async () => {
  const h = harness([review, review]);
  h.statuses.push("published", "review");
  expect(await h.execute()).toMatchObject({ reason: "review", reviewRepairs: 1 });
  expect(h.calls).toHaveLength(2);
});
it.each(["blocked", "optional"] as const)("does not dispatch %s feedback", async (feedback) => {
  const h = harness([{ checks: [pass], review: feedback }]);
  expect(await h.execute()).toMatchObject({ reason: "review" });
  expect(h.calls).toHaveLength(1);
});
