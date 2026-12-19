const text = Schema.String.check(Schema.isTrimmed(), Schema.isNonEmpty());
const repository = Schema.String.check(Schema.isPattern(/^[a-z\d-]+\/[a-z\d_.-]+$/i));
const Target = Schema.Struct({
  repository,
  project: Schema.String.check(Schema.isPattern(/^\/./)),
  required_checks: Schema.Array(text).check(Schema.isMinLength(1)),
  implementation_checks: Schema.Array(text),
});

const Policy = Schema.Struct({
  trusted_owners: Schema.Array(text).check(Schema.isMinLength(1)),
  trusted_authors: Schema.Array(text).check(Schema.isMinLength(1)),
  trusted_labelers: Schema.Array(text).check(Schema.isMinLength(1)),
  blocked_repositories: Schema.Array(repository),
  repositories: Schema.Array(Target).check(Schema.isMinLength(1)),
  concurrency: Schema.Int.check(Schema.isGreaterThan(0)),
  model: Schema.Struct({
    instance_id: text,
    name: text,
    options: Schema.Array(Schema.Struct({ id: text, value: Schema.Union([text, Schema.Boolean]) })),
  }),
});
export type Policy = typeof Policy.Type;
export type Target = typeof Target.Type;

export function configuration(json: string | undefined): Policy | undefined {
  const decoded = Schema.decodeUnknownOption(Schema.fromJsonString(Policy))(json, {
    onExcessProperty: "error",
  });
  if (Option.isNone(decoded)) return undefined;
  const names = decoded.value.repositories.map((target) => target.repository.toLowerCase());
  return new Set(names).size === names.length ? decoded.value : undefined;
}

export function selectTarget(policy: Policy, name: string): Target | undefined {
  const owner = name.split("/")[0];
  if (!owner || !policy.trusted_owners.includes(owner)) return undefined;
  if (policy.blocked_repositories.some((repo) => repo.toLowerCase() === name.toLowerCase()))
    return undefined;
  return policy.repositories.find((target) => target.repository === name);
}

const actor = Schema.NullOr(Schema.Struct({ id: text }));
const label = Schema.Struct({ name: Schema.String });
export const Issue = Schema.Struct({
  number: Schema.Int.check(Schema.isGreaterThan(0)),
  state: Schema.String,
  url: Schema.String,
  title: Schema.String,
  body: Schema.String,
  author: actor,
  editor: actor,
  lastEditedAt: Schema.NullOr(Schema.String),
  renames: Schema.Struct({
    nodes: Schema.Array(Schema.Struct({ currentTitle: Schema.String, actor })),
  }),
  labels: Schema.Struct({ nodes: Schema.Array(label) }),
  timelineItems: Schema.Struct({
    nodes: Schema.Array(
      Schema.Struct({
        __typename: Schema.String,
        actor: Schema.optional(actor),
        label,
      }),
    ),
  }),
});
export type Issue = typeof Issue.Type;

function trusted(user: typeof actor.Type | undefined, ids: readonly string[]): boolean {
  return !!user && ids.includes(user.id);
}

export function eligible(policy: Policy, target: Target, issue: Issue): boolean {
  const isRun = (label: { readonly name: string }) => label.name === "agent:run";
  // An old trusted label must not authorize a later re-application by another actor.
  const last = issue.timelineItems.nodes.findLast((event) => isRun(event.label));
  // GitHub records title changes separately from body edits.
  const rename = issue.renames.nodes.at(-1);
  return (
    issue.state === "OPEN" &&
    issue.url === `https://github.com/${target.repository}/issues/${issue.number}` &&
    issue.labels.nodes.some(isRun) &&
    trusted(issue.author, policy.trusted_authors) &&
    (!rename ||
      (rename.currentTitle === issue.title && trusted(rename.actor, policy.trusted_authors))) &&
    (issue.lastEditedAt === null || trusted(issue.editor, policy.trusted_authors)) &&
    last?.__typename === "LabeledEvent" &&
    trusted(last.actor, policy.trusted_labelers)
  );
}

export function issueKey(repository: string, number: number): string {
  return `issue-to-pr/${repository.toLowerCase()}/${number}`;
}
