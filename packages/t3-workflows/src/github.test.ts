import { decide } from "./ci_failure.ts";
import { issue, policy, target } from "../tests/fixtures.ts";
import { github } from "./github.ts";

const revision = { branch: "feat/issue-7", head: "a".repeat(40) };
const check = {
  __typename: "CheckRun",
  databaseId: 123,
  name: "test",
  status: "COMPLETED",
  conclusion: "SUCCESS",
  checkSuite: { workflowRun: { databaseId: 321 } },
};
const pageInfo = { hasNextPage: false };
function response(nodes: unknown[], sha = revision.head) {
  const pullRequest = {
    state: "OPEN",
    mergeable: "MERGEABLE",
    reviewDecision: null,
    headRefOid: revision.head,
    headRefName: revision.branch,
    headRepository: { nameWithOwner: target.repository },
    reviewThreads: { pageInfo, nodes: [{ isResolved: true }] },
    commits: {
      nodes: [{ commit: { oid: sha, statusCheckRollup: { contexts: { pageInfo, nodes } } } }],
    },
  };
  return {
    data: { repository: { nameWithOwner: target.repository, isPrivate: false, pullRequest } },
  };
}
const inspect = async (data: unknown) =>
  decide(target, await github(async () => JSON.stringify(data)).inspect(target, 42), revision, []);

it("checks origin and passes only trusted issue content to the worker", async () => {
  const data = {
    data: {
      repository: {
        nameWithOwner: target.repository,
        isPrivate: false,
        defaultBranchRef: { name: "trunk" },
        issue,
      },
    },
  };
  const repo = (origin: string) =>
    github(async (tool) => (tool === "git" ? origin : JSON.stringify(data)));
  expect(
    await repo("https://github.com/example/widget.git").prepare(policy, target, issue.number),
  ).toMatchObject({ base: "trunk", issue });
  await expect(
    repo("git@github.com:fork/widget.git").prepare(policy, target, issue.number),
  ).rejects.toThrow();
});
it("pages through eligible open issues without trusting comments or unlabelled issues", async () => {
  const pages = [[{ ...issue, labels: { nodes: [] } }], [issue]];
  const api = github(async () =>
    JSON.stringify({
      data: {
        repository: {
          nameWithOwner: target.repository,
          isPrivate: false,
          issues: {
            nodes: pages.shift(),
            pageInfo: { hasNextPage: !!pages.length, endCursor: "next" },
          },
        },
      },
    }),
  );
  expect(await api.scan(policy, target)).toEqual([7]);
});
it("checks the commit and review threads even on a passing rollup", async () => {
  const data = response([check]);
  expect(await inspect(data)).toEqual({ kind: "passed" });
  expect(await inspect(response([check], "stale"))).toMatchObject({ reason: "stale_head" });
  data.data.repository.pullRequest.reviewThreads.nodes = [{ isResolved: false }];
  expect(await inspect(data)).toMatchObject({ reason: "review" });
});
it.each(["SKIPPED", "NEUTRAL", "CANCELLED", "STALE"])(
  "does not count %s as success",
  async (conclusion) => {
    expect(await inspect(response([{ ...check, conclusion }]))).toMatchObject({ kind: "handoff" });
  },
);
it("rejects partial GraphQL results and checks unexpected status contexts", async () => {
  await expect(
    inspect({ ...response([check]), errors: [{ message: "failure" }] }),
  ).rejects.toThrow();
  expect(
    await inspect(
      response([check, { __typename: "StatusContext", context: "other", state: "FAILURE" }]),
    ),
  ).toMatchObject({ kind: "handoff" });
});
it("only uses evidence for the exact failed job and reruns via the gateway", async () => {
  const calls: string[][] = [];
  const api = github(async (tool, args) => {
    calls.push([tool, ...args]);
    if (tool === "gh") return JSON.stringify(response([{ ...check, conclusion: "FAILURE" }]));
    return JSON.stringify({
      op: "run.logs",
      result: {
        logs: [
          { job_id: 10, log: "test result: FAILED" },
          { job_id: 123, log: "HTTP 502" },
        ],
      },
    });
  });
  expect(decide(target, await api.inspect(target, 42), revision, [])).toEqual({
    kind: "rerun",
    run: 321,
    job: 123,
  });
  await api.rerun(target, 321);
  expect(calls.at(-1)).toEqual([
    "gh-gw",
    "run",
    "rerun-failed",
    "--repo",
    target.repository,
    "--run-id",
    "321",
  ]);
});

it("does not request vanished logs for the superseded job after a rerun", async () => {
  const api = github(async (tool) => {
    if (tool !== "gh") throw new Error("job has no logs left");
    return JSON.stringify(response([{ ...check, conclusion: "FAILURE" }]));
  });
  expect(decide(target, await api.inspect(target, 42, 123), revision, [], 123)).toEqual({
    kind: "wait",
  });
});
