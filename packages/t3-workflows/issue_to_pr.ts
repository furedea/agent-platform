import { github } from "./src/github.ts";
import { configuration } from "./src/issue_guard.ts";
import { register } from "./src/workflow.ts";

const policy = configuration(process.env.T3_ISSUE_TO_PR);
if (policy) register(policy, github());
