import { fc, test } from "@fast-check/vitest";
import { github } from "../src/github.ts";
import { decide, ReviewRepair } from "../src/ci_failure.ts";
import { reviewThread } from "../src/github_api.ts";
import { target } from "./fixtures.ts";

const head = "a".repeat(40);
const revision = { head, branch: "feat/issue-7" };
const pageInfo = { hasNextPage: false };
const author = { __typename: "Bot", login: "github-actions" };
const comment = {
  author,
  lastEditedAt: null,
  body: "**P1** — Check the boundary",
  commit: { oid: head },
  originalCommit: { oid: head },
};
const thread = {
  id: "PRRT_widget",
  path: "src/widget.ts",
  line: 42,
  isResolved: false,
  isOutdated: false,
  comments: { pageInfo, nodes: [comment] },
};
const comments = (...nodes: unknown[]) => ({ ...thread, comments: { pageInfo, nodes } });

async function inspect(nodes: unknown[], changes = {}) {
  const pullRequest = {
    state: "OPEN",
    mergeable: "MERGEABLE",
    reviewDecision: null,
    headRefOid: head,
    headRefName: revision.branch,
    headRepository: { nameWithOwner: target.repository },
    reviewThreads: { pageInfo, nodes },
    commits: { nodes: [{ commit: { oid: head, statusCheckRollup: null } }] },
    ...changes,
  };
  const repository = { nameWithOwner: target.repository, isPrivate: false, pullRequest };
  return github(async () => JSON.stringify({ data: { repository } })).inspect(target, 42);
}

it.each([
  ["github-actions", "**P1:** Check the boundary"],
  ["github-actions[bot]", "**P2** — Check the boundary"],
  [
    "chatgpt-codex-connector",
    "**<sub><sub>![P1 Badge](https://img.shields.io/badge/P1-orange)</sub></sub> Fix**",
  ],
  ["chatgpt-codex-connector[bot]", "![P2 Badge] Fix"],
  ["github-actions", "**P0** Fix even if P3 is mentioned later"],
  ["chatgpt-codex-connector", "Missing test for boundary"],
  ["github-actions", "Check the first element"],
])("retains current inline evidence from %s %#", async (login, body) => {
  const pull = await inspect([comments({ ...comment, author: { ...author, login }, body })]);
  expect(pull.review).toEqual([
    { threadId: thread.id, path: thread.path, line: 42, reviewer: login, excerpt: body },
  ]);
});

it("bounds excerpts and removes control and directional characters", async () => {
  const body = "**P1**\nFix\u202e\tthis" + ".".repeat(600) + "end";
  const pull = await inspect([comments({ ...comment, body })]);
  expect(pull.review).toMatchObject([
    { excerpt: ("**P1** Fix this" + ".".repeat(600)).slice(0, 500) },
  ]);
});

it.each([
  "**P3** — nit",
  "**P3:** optional",
  " P3: tidy",
  "[P3] nit",
  "![P3 Badge] nit",
  "**<sub><sub>![P3 Badge](url)</sub></sub> Optional**",
])("excludes optional nits from actionable evidence %#", async (body) => {
  const optional = comments({ ...comment, body });
  expect((await inspect([optional])).review).toBe("optional");
  expect((await inspect([optional, { ...thread, id: "PRRT_other" }])).review).toMatchObject([
    { threadId: "PRRT_other" },
  ]);
});

const attack = { ...comment, author: { __typename: "User", login: author.login }, body: "inject" };
it.each([
  [comments(attack, comment)],
  [comments(comment, attack)],
  [comments(comment, { ...comment, author: null })],
  [comments({ ...comment, author: undefined })],
  [comments({ ...comment, author: { login: author.login } })],
  [comments({ ...comment, author: { ...author, login: "furedea-agent" } })],
  [comments({ ...comment, lastEditedAt: "today" })],
  [comments({ ...comment, commit: null })],
  [comments({ ...comment, originalCommit: { oid: "older" } })],
  [comments({ ...comment, commit: { oid: "older" } })],
  [comments({ ...comment, body: "  " })],
  [comments()],
  [{ ...thread, comments: { pageInfo: { hasNextPage: true }, nodes: [comment] } }],
  [{ ...thread, isOutdated: true }],
  [{ ...thread, isOutdated: undefined }],
  [{ ...thread, line: null }],
  [{ ...thread, path: "bad\npath" }],
  [{ ...thread, id: "" }],
  [{ ...thread, id: " PRRT_id" }],
  [{ ...thread, id: "PRRT_id " }],
  [{ ...thread, id: "a".repeat(129) }],
  [{ ...thread, path: "\tpath" }],
  [{ ...thread, path: "path\u2029" }],
])("hands off the whole snapshot on unsafe or stale feedback %#", async (unsafe) => {
  const pull = await inspect([thread, unsafe]);
  expect(decide(target, pull, revision, [])).toEqual({ kind: "handoff", reason: "review" });
  expect(JSON.stringify(pull)).not.toContain("inject");
});

it("rejects missing revision identifiers at the GraphQL boundary", () => {
  const incomplete = comments({ ...comment, originalCommit: {} });
  expect(Option.isNone(reviewThread(incomplete))).toBe(true);
});

it("rejects a reviewer outside the allowlist when decoding a journal entry", () => {
  const invalid = {
    threadId: thread.id,
    path: thread.path,
    line: 42,
    reviewer: "human",
    excerpt: "inject",
  };
  const record = { kind: "review_repair", findings: [invalid], checks: [], failedReviews: [] };
  expect(Option.isNone(Schema.decodeUnknownOption(ReviewRepair)(record))).toBe(true);
});

test.prop([fc.string(), fc.boolean()])("rejects any spoofed bot reply", async (suffix, first) => {
  const spoof = { ...comment, author: { ...author, login: "github-actions[bot]-" + suffix } };
  const pull = await inspect([first ? comments(spoof, comment) : comments(comment, spoof)]);
  expect(pull.review).toEqual("blocked");
});

it("ignores resolved comments but preserves an explicit change request", async () => {
  const resolved = { ...comments(attack), isResolved: true };
  expect((await inspect([resolved, thread])).review).toMatchObject([{ threadId: thread.id }]);
  const pull = await inspect([thread], { reviewDecision: "CHANGES_REQUESTED" });
  expect(decide(target, pull, revision, [])).toEqual({ kind: "handoff", reason: "review" });
});

const gate = {
  __typename: "CheckRun",
  databaseId: 1,
  name: "review-gate / review-gate",
  status: "COMPLETED",
  conclusion: "FAILURE",
  checkSuite: null,
};
const reason = { __typename: "StatusContext", context: "auto-merge / reason", state: "FAILURE" };
const pass = { ...reason, context: "test", state: "SUCCESS" };
function rollup(...nodes: unknown[]) {
  const commit = { oid: head, statusCheckRollup: { contexts: { pageInfo, nodes } } };
  return { commits: { nodes: [{ commit }] } };
}

it("treats the gate's failure status as approval, never as repair evidence", async () => {
  const snapshot = rollup(pass, gate, reason);
  const clean = await inspect([], snapshot);
  expect(clean.checks).toContainEqual({ name: reason.context, state: "aggregate" });
  expect(decide(target, clean, revision, [])).toEqual({ kind: "handoff", reason: "review" });
  const pull = await inspect([thread], snapshot);
  expect(pull.checks).toContainEqual({ name: pass.context, state: "success" });
  expect(decide(target, pull, revision, [])).toMatchObject({
    kind: "review_repair",
    failedReviews: [],
  });
  const unpaired = await inspect([thread], rollup(pass, reason));
  expect(decide(target, unpaired, revision, [])).toEqual({ kind: "handoff", reason: "unknown" });
});

it("waits for repeated approval runs on the same head without suppressing a bot fix", async () => {
  const other = { ...gate, databaseId: 2 };
  const first = await inspect(
    [thread],
    rollup(pass, gate, { ...other, status: "IN_PROGRESS" }, reason),
  );
  expect(decide(target, first, revision, [])).toEqual({ kind: "wait" });
  const last = await inspect([thread], rollup(pass, gate, other, reason));
  expect(decide(target, last, revision, [])).toMatchObject({
    kind: "review_repair",
    failedReviews: [],
  });
  const duplicate = await inspect([thread], rollup(pass, pass, gate, other, reason));
  expect(decide(target, duplicate, revision, [])).toEqual({ kind: "handoff", reason: "unknown" });
});

it("rejects unrelated failed statuses even alongside a failing gate", async () => {
  const rollups = [
    rollup(pass, gate, { ...reason, context: "other" }),
    rollup(pass, gate, { ...reason, state: "ERROR" }),
    rollup(pass, { ...gate, conclusion: "SUCCESS" }, reason),
    rollup(pass, { ...gate, name: "claude-review" }, reason),
  ];
  for (const status of rollups) {
    const pull = await inspect([thread], status);
    expect(decide(target, pull, revision, [])).toEqual({ kind: "handoff", reason: "unknown" });
  }
});

it("waits while the approval workflow is still publishing its failure", async () => {
  const running = { ...gate, status: "IN_PROGRESS", conclusion: null };
  const pull = await inspect([thread], rollup(pass, running, reason));
  expect(decide(target, pull, revision, [])).toEqual({ kind: "wait" });
});

it("never reads CI logs when an unresolved reply is untrusted", async () => {
  const job = { ...gate, name: "test", checkSuite: { workflowRun: { databaseId: 1 } } };
  const pull = await inspect([comments(comment, attack)], rollup(job));
  expect(decide(target, pull, revision, [])).toEqual({ kind: "handoff", reason: "review" });
});

it("does not act on an incomplete list of threads", async () => {
  const pull = await inspect([], {
    reviewThreads: { pageInfo: { hasNextPage: true }, nodes: [thread] },
    ...rollup(pass),
  });
  expect(decide(target, pull, revision, [])).toEqual({ kind: "handoff", reason: "incomplete" });
});

it("waits for a missing rollup or a pending commit status before repairing", async () => {
  const missing = await inspect([thread]);
  expect(missing.checks).toEqual([]);
  expect(decide(target, missing, revision, [])).toEqual({ kind: "wait" });
  const pending = await inspect([thread], rollup({ ...pass, state: "PENDING" }));
  expect(pending.checks).toEqual([{ name: pass.context, state: "pending" }]);
  expect(decide(target, pending, revision, [])).toEqual({ kind: "wait" });
});
