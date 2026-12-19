import { fc, test } from "@fast-check/vitest";
import { event, issue, policy, target } from "../tests/fixtures.ts";
import { configuration, eligible, issueKey, selectTarget, Issue } from "./issue_guard.ts";

it("requires explicit configuration and selects the authorized project", () => {
  expect(configuration(JSON.stringify(policy))).toEqual(policy);
  expect(selectTarget(policy, target.repository)).toEqual(target);
});
it.each([
  undefined,
  "",
  "{",
  "null",
  "{}",
  ...[
    { concurrency: 0 },
    { concurrency: 1.2 },
    { concurrency: -1 },
    { model: {} },
    { trusted_authors: [] },
    { trusted_labelers: [] },
    { trusted_owners: [] },
    { blocked_repositories: [""] },
    { repositories: [target, target] },
    { repositories: [{ ...target, required_checks: [] }] },
    { repositories: [{ ...target, project: "." }] },
  ].map((change) => JSON.stringify({ ...policy, ...change })),
])("disables invalid config %#", (json) => {
  expect(configuration(json)).toBeUndefined();
});
it.each([
  { trusted_owners: ["other"] },
  { repositories: [] },
  { blocked_repositories: ["EXAMPLE/widget"] },
])("requires owner and repository approval and honors blocks %#", (change) => {
  expect(selectTarget({ ...policy, ...change }, target.repository)).toBeUndefined();
});
it("allows a later label by a trusted actor and trusted edits", () => {
  expect(
    eligible(policy, target, {
      ...issue,
      lastEditedAt: "today",
      editor: issue.author,
      timelineItems: {
        nodes: [{ ...event, actor: null }, event, { ...event, label: { name: "other" } }],
      },
    }),
  ).toBe(true);
});
it.each([
  { state: "CLOSED" },
  { author: null },
  { author: { id: "external" } },
  { editor: { id: "external" }, lastEditedAt: "today" },
  { lastEditedAt: "today" },
  { labels: { nodes: [] } },
  { timelineItems: { nodes: [] } },
  { url: "https://github.com/other/widget/issues/7" },
  { number: 8 },
  ...[
    { ...event, actor: null },
    { ...event, actor: issue.author },
    { ...event, __typename: "UnlabeledEvent" },
  ].map((last) => ({ timelineItems: { nodes: [event, last] } })),
])("denies untrusted, incomplete and stale issues %#", (change) => {
  expect(eligible(policy, target, { ...issue, ...change })).toBe(false);
});
test.prop([fc.integer({ min: 1, max: 1000000 })])(
  "deduplicates repeated events across case changes but keeps distinct issues",
  (n) => {
    expect(issueKey("Org/Repo", n)).toBe(issueKey("org/repo", n));
    expect(issueKey("Org/Repo", n)).not.toBe(issueKey("org/repo", n + 1));
    expect(issueKey("Org/Repo", n)).not.toBe(issueKey("org/other", n));
  },
);

it("uses a canonical namespace for persistent receipts", () => {
  expect(issueKey("Org/Repo", 3)).toBe("issue-to-pr/org/repo/3");
});
it("accepts multiple approved repos and blocks malformed filter entries and misspelled settings", () => {
  const more = { ...target, repository: "org1/widget2" };
  const good = { ...policy, repositories: [target, more] };
  expect(configuration(JSON.stringify(good))).toEqual(good);
  for (const bad of [
    { blocked_repository: [] },
    { blocked_repositories: ["org/repo/sub"] },
    { blocked_repositories: ["org/repo!"] },
    { blocked_repositories: ["!org/repo"] },
    { repositories: [{ ...target, project: "relative/path" }] },
    { repositories: [{ ...target, project: "/" }] },
    { repositories: [target, { ...target, repository: "Example/Widget" }] },
    { model: { ...policy.model, options: [{}] } },
  ])
    expect(configuration(JSON.stringify({ ...policy, ...bad }))).toBeUndefined();
});
it("rejects unrelated labels even when the issue was previously authorized", () => {
  expect(eligible(policy, target, { ...issue, labels: { nodes: [{ name: "other" }] } })).toBe(
    false,
  );
});
it("applies blocks to mixed-case configured repositories", () => {
  const mixed = { ...target, repository: "Example/Widget" };
  const config = { ...policy, repositories: [mixed], trusted_owners: ["Example"] };
  expect(
    selectTarget({ ...config, blocked_repositories: ["example/widget"] }, mixed.repository),
  ).toBeUndefined();
  expect(selectTarget(config, mixed.repository)).toEqual(mixed);
});

it("requires an exact repository allowlist match even within one owner", () => {
  expect(selectTarget(policy, "example/other")).toBeUndefined();
  expect(
    selectTarget({ ...policy, blocked_repositories: ["example/other"] }, target.repository),
  ).toEqual(target);
});
it.each([
  { author: {} },
  { labels: {} },
  { timelineItems: {} },
  { timelineItems: { nodes: [{}] } },
  { labels: { nodes: [{}] } },
  { author: undefined },
])("rejects malformed authorization records at the boundary %#", (change) => {
  expect(Option.isNone(Schema.decodeUnknownOption(Issue)({ ...issue, ...change }))).toBe(true);
});

it.each([
  [{ actor: { id: "external" }, currentTitle: issue.title }, false],
  [{ actor: null, currentTitle: issue.title }, false],
  [{ actor: issue.author, currentTitle: "previous title" }, false],
  [{ actor: issue.author, currentTitle: issue.title }, true],
] as const)(
  "requires the current title to come from a trusted rename even without a body edit %#",
  (rename, expected) => {
    expect(eligible(policy, target, { ...issue, renames: { nodes: [rename] } })).toBe(expected);
  },
);
it("requires a complete rename history response", () => {
  expect(
    Option.isNone(Schema.decodeUnknownOption(Issue)({ ...issue, renames: { nodes: [{}] } })),
  ).toBe(true);
  expect(Option.isNone(Schema.decodeUnknownOption(Issue)({ ...issue, renames: {} }))).toBe(true);
});
