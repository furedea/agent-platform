// Narrow author-facing API from T3 v0.1.16's bundled workflows/{workflow,workflowAgent,
// stepServices,triggers}.ts. The server injects this API and doesn't ship an author SDK.
import type { Effect as Fx } from "effect/Effect";
import type { Codec } from "effect/Schema";
import type { Option } from "effect/Option";

type Thread = { readonly threadId: string };
type Failure = { readonly outcome: "failed"; readonly reason: string };
type Done<A> = { readonly outcome: "done"; readonly value: A };
type Tick = { readonly scheduledAt: string };
type Workflow<P> = { readonly name: string; readonly "~types"?: { payload: (payload: P) => void } };
type Trigger = { readonly kind: "schedule" };
type Launch = {
  readonly project: string;
  readonly model: {
    instanceId: string;
    model: string;
    options: readonly { readonly id: string; readonly value: string | boolean }[];
  };
  readonly issue: { project: string; url: string };
  readonly workspace: {
    type: "worktree";
    baseRef: string;
    startFromOrigin: boolean;
    branch: string;
  };
};
declare global {
  const T3: {
    Tick: Codec<Tick, Tick>;
    every(interval: string): Trigger;
    workflow<P, A>(
      name: string,
      options: {
        version: number;
        payload: Codec<P, P>;
        concurrency: number;
        resumeAfter: readonly string[];
        triggers?: readonly Trigger[];
      },
      body: (payload: P, run: { id: string }) => Fx<A, unknown>,
    ): Workflow<P>;
    start<P>(
      definition: Workflow<P>,
      payload: P,
      options: { key: string },
    ): Fx<{ runId: string }, unknown>;
    step: {
      try<A, E>(
        name: string,
        options: { returns: Codec<A, A>; retry: { times: number } },
        code: Fx<A, E>,
      ): Fx<Done<A> | Failure>;
    };
    stop(reason: string): Fx<never, unknown>;
    sleep(name: string, duration: string): Fx<void>;
    agent: {
      try<A>(
        name: string,
        options: {
          brief: string;
          returns: Codec<A, A>;
          timeout: string;
        } & (Launch | { thread: Thread }),
      ): Fx<(Done<A> & { thread: Thread }) | (Failure & { thread?: Thread })>;
    };
    store: {
      entry<A>(
        key: string,
        schema: Codec<A, A>,
      ): { get: Fx<Option<A>, unknown>; set(value: A): Fx<void, unknown> };
      transaction<A, E>(code: Fx<A, E>): Fx<A, E>;
    };
  };
}
