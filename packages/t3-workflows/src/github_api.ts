import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { Reviewer } from "./ci_failure.ts";
import type { Target } from "./issue_guard.ts";

export type Command = (tool: "gh" | "gh-gw" | "git", args: string[]) => Promise<string>;
export const command: Command = async (tool, args) => {
  const { stdout } = await promisify(execFile)(tool, args, {
    timeout: 30_000,
    maxBuffer: 8 * 1024 * 1024,
  });
  return stdout.trim();
};

const issueFields = `number url state title body lastEditedAt
  author { ... on Node { id } } editor { ... on Node { id } }
  labels(first:100) { nodes { name } }
  renames: timelineItems(last:1, itemTypes:[RENAMED_TITLE_EVENT]) {
    nodes { ... on RenamedTitleEvent { currentTitle actor { ... on Node { id } } } }
  }
  timelineItems(last:100, itemTypes:[LABELED_EVENT,UNLABELED_EVENT]) {
    nodes {
      __typename
      ... on LabeledEvent { actor { ... on Node { id } } label { name } }
      ... on UnlabeledEvent { label { name } }
    }
  }`;

export const queries = {
  scan: `issues(first:25, after:$cursor, states:[OPEN], labels:["agent:run"]) {
    pageInfo { hasNextPage endCursor } nodes { ${issueFields} }
  }`,
  prepare: `defaultBranchRef { name } issue(number:$number) { ${issueFields} }`,
  inspect: `pullRequest(number:$number) {
    state headRefName headRefOid headRepository { nameWithOwner } mergeable reviewDecision
    reviewThreads(first:100) { pageInfo { hasNextPage } nodes {
      id isResolved isOutdated path line
      comments(first:10) { pageInfo { hasNextPage } nodes {
        author { __typename login } lastEditedAt body commit { oid } originalCommit { oid }
      } }
    } }
    commits(last:1) { nodes { commit { oid statusCheckRollup {
      contexts(first:100) { pageInfo { hasNextPage } nodes {
        __typename
        ... on CheckRun { databaseId name status conclusion checkSuite { workflowRun { databaseId } } }
        ... on StatusContext { context state }
      } }
    } } } }
  }`,
};

// Only a read query goes through gh. Neither shell text nor the API host comes from the issue.
export async function read(
  run: Command,
  target: Target,
  query: string,
  variable: string | number | null,
) {
  const [owner, name] = target.repository.split("/");
  const declaration = typeof variable === "number" ? "$number:Int!" : "$cursor:String";
  const document = `query($owner:String!, $name:String!, ${declaration}) {
    repository(owner:$owner, name:$name) { nameWithOwner isPrivate ${query} }
  }`;
  const args = [
    "api",
    "graphql",
    "--hostname",
    "github.com",
    "-f",
    `query=${document}`,
    "-f",
    `owner=${owner}`,
    "-f",
    `name=${name}`,
  ];
  if (typeof variable === "number") args.push("-F", `number=${variable}`);
  else if (variable !== null) args.push("-f", `cursor=${variable}`);
  const envelope = Schema.Struct({
    errors: Schema.optional(Schema.Never),
    data: Schema.Struct({ repository: Schema.Record(Schema.String, Schema.Unknown) }),
  });
  const {
    data: { repository },
  } = Schema.decodeUnknownSync(Schema.fromJsonString(envelope))(await run("gh", args));
  if (repository.nameWithOwner !== target.repository || repository.isPrivate !== false)
    throw new Error("repository_mismatch");
  return repository;
}

const pageInfo = Schema.Struct({ hasNextPage: Schema.Boolean });
const positiveInt = Schema.Int.check(Schema.isGreaterThan(0));
const revision = Schema.Struct({ oid: Schema.String });
const botComment = Schema.Struct({
  author: Schema.Struct({ __typename: Schema.Literal("Bot"), login: Reviewer }),
  lastEditedAt: Schema.Null,
  body: Schema.String,
  commit: revision,
  originalCommit: revision,
});
// Decode the whole thread, including replies, before exposing even one excerpt.
export const reviewThread = Schema.decodeUnknownOption(
  Schema.Union([
    Schema.Struct({ isResolved: Schema.Literal(true) }),
    Schema.Struct({
      isResolved: Schema.Literal(false),
      isOutdated: Schema.Literal(false),
      id: Schema.String.check(Schema.isPattern(/^[\w+/=-]{1,128}$/)),
      path: Schema.String.check(Schema.isPattern(/^[^\p{Cc}\p{Cf}\p{Zl}\p{Zp}]+$/u)),
      line: positiveInt,
      comments: Schema.Struct({
        pageInfo: Schema.Struct({ hasNextPage: Schema.Literal(false) }),
        nodes: Schema.NonEmptyArray(botComment),
      }),
    }),
  ]),
);

const Context = Schema.Union([
  Schema.Struct({
    __typename: Schema.Literal("CheckRun"),
    databaseId: Schema.NullOr(positiveInt),
    name: Schema.String,
    status: Schema.String,
    conclusion: Schema.NullOr(Schema.String),
    checkSuite: Schema.NullOr(
      Schema.Struct({
        workflowRun: Schema.NullOr(Schema.Struct({ databaseId: positiveInt })),
      }),
    ),
  }),
  Schema.Struct({
    __typename: Schema.Literal("StatusContext"),
    context: Schema.String,
    state: Schema.String,
  }),
]);
export type Context = typeof Context.Type;

const commit = Schema.Struct({
  oid: Schema.String,
  statusCheckRollup: Schema.NullOr(
    Schema.Struct({
      contexts: Schema.Struct({ pageInfo, nodes: Schema.Array(Context) }),
    }),
  ),
});
export const PullRequest = Schema.Struct({
  headRefName: Schema.String,
  headRefOid: Schema.String,
  headRepository: Schema.Struct({ nameWithOwner: Schema.String }),
  state: Schema.String,
  mergeable: Schema.String,
  reviewDecision: Schema.NullOr(Schema.String),
  reviewThreads: Schema.Struct({
    pageInfo,
    nodes: Schema.Array(Schema.Unknown),
  }),
  commits: Schema.Struct({ nodes: Schema.Tuple([Schema.Struct({ commit })]) }),
});
export const Logs = Schema.fromJsonString(
  Schema.Struct({
    op: Schema.Literal("run.logs"),
    result: Schema.Struct({
      logs: Schema.Array(Schema.Struct({ job_id: positiveInt, log: Schema.String })),
    }),
  }),
);
