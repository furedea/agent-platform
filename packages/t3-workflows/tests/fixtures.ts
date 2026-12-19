export const target = {
  repository: "example/widget",
  project: "/projects/widget",
  required_checks: ["test"],
  implementation_checks: ["test", "lint"],
};

export const policy = {
  trusted_owners: ["example"],
  trusted_authors: ["author"],
  trusted_labelers: ["owner"],
  blocked_repositories: [],
  repositories: [target],
  concurrency: 2,
  model: { instance_id: "provider", name: "model", options: [{ id: "effort", value: "high" }] },
};

export const label = { name: "agent:run" };
export const event = { __typename: "LabeledEvent", actor: { id: "owner" }, label };
export const issue = {
  number: 7,
  state: "OPEN",
  url: "https://github.com/example/widget/issues/7",
  title: "Add a widget",
  body: "Use repository conventions.",
  author: { id: "author" },
  editor: null,
  lastEditedAt: null,
  renames: { nodes: [] },
  labels: { nodes: [label] },
  timelineItems: { nodes: [event] },
};
