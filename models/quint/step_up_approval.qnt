// A step-up approval of a workflow-changing push, spent exactly once and only as approved:
// the state machine in crates/github-gateway/src/approval/state.rs, the store's
// consume/deny/expire/supersede in crates/github-gateway/src/approval/store.rs, the owner's
// approve in crates/github-gateway/src/operations/approval.rs, and the re-checks before the
// push in crates/github-gateway/src/operations/approved_push.rs.
//
// An agent's workflow-changing push is held as a pending approval binding one record: the
// lease, the new commit, the commits, the bundle digest, and the workflow-diff digest. The
// owner is shown that record and its digest, confirms on the device, and the store's locked
// `consume` re-checks that the approval is still pending, unexpired, and the digest the owner
// approved; only then may the Gateway mint a token and push, and only after re-checking that
// the stored bundle and the commits now presented are still the ones the record binds.
//
// Two approvals to the same branch stand in for successive pushes. The owner's prompt is the
// slow step: between `beginApproval` and `consume` the approval can be denied, expire, or be
// superseded by a newer push; between `consume` and dispatch its presented payload can change.
// Two prompts can be under way for the same approval at once (two approve requests), competing
// to consume it; outstanding requests are held separately from the approval records.
// Properties:
//
// - singleUse: no approval is dispatched twice.
// - consumedOnlyWithRecordDigest, consumedOnlyWhilePendingUnexpired: whatever is consumed was
//   consumed while pending, unexpired, and with the digest of the record the owner approved.
// - executedMatchesApprovedRecord: what is dispatched is the payload the record binds, never a
//   bundle, commits, or diff substituted after the approval.
// - executedOnlyWithApprovedDigest: what is dispatched was consumed with that record's digest.
// - atMostOnePendingPerBranch: creating an approval supersedes the branch's other pending one.
module step_up_approval {
  // Whether `consume` re-checks pending, expiry, and the digest under the store lock, instead
  // of trusting the checks made before the owner's prompt. `false` models the latter.
  const GUARDED_CONSUME: bool
  // Whether execution re-checks the presented bundle, commits, and diff against the record
  // before minting and pushing, instead of trusting the stored bundle. `false` models the latter.
  const GUARDED_BINDING: bool

  pure val APPROVALS = Set(1, 2)
  // Slots for approval requests whose prompt is under way.
  pure val PROMPT_SLOTS = Set(1, 2)
  // Ticks until an approval expires (15 minutes in the code).
  pure val TTL = 2
  pure val NOW_MAX = 4
  // The two pushes' payloads. Each field is a stand-in for a digest or object ID and differs
  // between the pushes, as a SHA-256 or a commit would.
  pure val PAYLOAD1 = { newOid: 1, bundle: 1, commits: 1, diff: 1 }
  pure val PAYLOAD2 = { newOid: 2, bundle: 2, commits: 2, diff: 2 }

  type Payload = { newOid: int, bundle: int, commits: int, diff: int }
  type Record = { id: int, newOid: int, bundle: int, commits: int, diff: int }
  type State =
    Pending
    | Consumed
    | Dispatched
    | Pushed
    | Failed
    | Unknown
    | Denied
    | Expired
    | Superseded
  // `settledAtConsume` and `expiredAtConsume` record what held when the approval was consumed,
  // so an invariant can still speak of it after the state has moved on.
  type Approval = {
    exists: bool,
    record: Record,
    state: State,
    expiresAt: int,
    approvedDigest: int,
    settledAtConsume: bool,
    expiredAtConsume: bool,
  }
  type Executed = { id: int, payload: Payload, approvedDigest: int }
  // One outstanding approval request: which approval it prompts for, and the digest it carries.
  // `approval` is 0 when the slot is free.
  type Prompt = { approval: int, digest: int }

  pure def payloadFor(id: int): Payload = if (id == 1) PAYLOAD1 else PAYLOAD2

  pure def payloadOf(record: Record): Payload = {
    newOid: record.newOid, bundle: record.bundle, commits: record.commits, diff: record.diff
  }

  // Stands in for SHA256(JCS(record)): injective over this finite domain (every field is a
  // digit below 10), as a cryptographic digest is assumed to be.
  pure def recordDigest(record: Record): int =
    record.id * 10000 + record.newOid * 1000 + record.bundle * 100 + record.commits * 10 +
      record.diff

  pure val dummyApproval = {
    exists: false,
    record: { id: 0, newOid: 0, bundle: 0, commits: 0, diff: 0 },
    state: Pending,
    expiresAt: 0,
    approvedDigest: 0,
    settledAtConsume: false,
    expiredAtConsume: false,
  }

  pure val dummyPrompt = { approval: 0, digest: 0 }

  // The approvals by ID; `prompts` holds the outstanding prompt requests by slot, separately
  // from the records, so two requests can compete to consume the same approval; `presented`
  // is what executing the push would now push: the stored bundle's new commit, commits, and
  // workflow diff.
  var approvals: int -> Approval
  var prompts: int -> Prompt
  var presented: int -> Payload
  var now: int
  var nextId: int
  var dispatches: int -> int
  var executed: Set[Executed]

  action init = all {
    approvals' = APPROVALS.mapBy(id => dummyApproval),
    prompts' = PROMPT_SLOTS.mapBy(slot => dummyPrompt),
    presented' = APPROVALS.mapBy(id => PAYLOAD1),
    now' = 0,
    nextId' = 1,
    dispatches' = APPROVALS.mapBy(id => 0),
    executed' = Set(),
  }

  // The Gateway holds a workflow-changing push: a new pending approval, superseding the same
  // branch's still-pending approval (a same-push re-push is modelled in the Rust tests, not
  // here). A prompt already under way for the superseded approval keeps its digest.
  action create = {
    val id = nextId
    val payload = payloadFor(id)
    val record = {
      id: id,
      newOid: payload.newOid,
      bundle: payload.bundle,
      commits: payload.commits,
      diff: payload.diff,
    }
    val otherId = if (id == 1) 2 else 1
    val other = approvals.get(otherId)
    val supersededOther =
      if (other.exists and other.state == Pending) { ...other, state: Superseded } else other
    all {
      nextId <= 2,
      approvals' = approvals
        .set(id, {
          exists: true,
          record: record,
          state: Pending,
          expiresAt: now + TTL,
          approvedDigest: 0,
          settledAtConsume: false,
          expiredAtConsume: false,
        })
        .set(otherId, supersededOther),
      prompts' = prompts,
      presented' = presented.set(id, payload),
      now' = now,
      nextId' = nextId + 1,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  action tick = all {
    now < NOW_MAX,
    approvals' = approvals,
    prompts' = prompts,
    presented' = presented,
    now' = now + 1,
    nextId' = nextId,
    dispatches' = dispatches,
    executed' = executed,
  }

  // The owner is prompted for a digest. Which digest is checked again at `consume`; this step
  // only records that a prompt is under way, so the slow prompt can be interleaved with
  // everything else. (The code also refuses a mismatched digest before prompting; that refusal
  // spends nothing and is not what keeps a spent approval spent.)
  action beginApproval(slot: int, id: int): bool = {
    val approval = approvals.get(id)
    val otherDigest = if (id == 1) 22222 else 11111
    all {
      approval.exists,
      approval.state == Pending,
      prompts.get(slot).approval == 0,
      nondet digest = Set(recordDigest(approval.record), otherDigest).oneOf()
      prompts' = prompts.set(slot, { approval: id, digest: digest }),
      approvals' = approvals,
      presented' = presented,
      now' = now,
      nextId' = nextId,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  // The prompt has answered, and the store's locked `consume` runs: pending, unexpired, and
  // the digest the owner approved, or nothing is consumed and the prompt is spent. A due
  // pending approval is marked expired on the way, as `unexpired_pending` does.
  action consume(slot: int): bool = {
    val prompt = prompts.get(slot)
    val approval = approvals.get(prompt.approval)
    val digest = prompt.digest
    val correct = approval.state == Pending and now < approval.expiresAt and
      digest == recordDigest(approval.record)
    all {
      prompt.approval != 0,
      if (not(GUARDED_CONSUME) or correct) all {
        approvals' = approvals.set(prompt.approval, {
          ...approval,
          state: Consumed,
          approvedDigest: digest,
          settledAtConsume: approval.state != Pending,
          expiredAtConsume: now >= approval.expiresAt,
        }),
        prompts' = prompts.set(slot, dummyPrompt),
        presented' = presented,
        now' = now,
        nextId' = nextId,
        dispatches' = dispatches,
        executed' = executed,
      } else if (approval.state == Pending and now >= approval.expiresAt) all {
        approvals' = approvals.set(prompt.approval, { ...approval, state: Expired }),
        prompts' = prompts.set(slot, dummyPrompt),
        presented' = presented,
        now' = now,
        nextId' = nextId,
        dispatches' = dispatches,
        executed' = executed,
      } else all {
        approvals' = approvals,
        prompts' = prompts.set(slot, dummyPrompt),
        presented' = presented,
        now' = now,
        nextId' = nextId,
        dispatches' = dispatches,
        executed' = executed,
      },
    }
  }

  // The owner denies the approval, if it is still pending and unexpired.
  action deny(id: int): bool = {
    val approval = approvals.get(id)
    all {
      approval.exists,
      approval.state == Pending,
      now < approval.expiresAt,
      approvals' = approvals.set(id, { ...approval, state: Denied }),
      prompts' = prompts,
      presented' = presented,
      now' = now,
      nextId' = nextId,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  // The expiry sweep ends a due pending approval.
  action expireDue(id: int): bool = {
    val approval = approvals.get(id)
    all {
      approval.exists,
      approval.state == Pending,
      now >= approval.expiresAt,
      approvals' = approvals.set(id, { ...approval, state: Expired }),
      prompts' = prompts,
      presented' = presented,
      now' = now,
      nextId' = nextId,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  // Between `consume` and dispatch, what executing the push would push is no longer what the
  // record binds: the stored bundle was substituted, or the history the bundle is reviewed
  // against moved. (Substitution before the approval is the same presented value at dispatch.)
  action tamper(id: int): bool = {
    val approval = approvals.get(id)
    val payload = if (presented.get(id) == PAYLOAD1) PAYLOAD2 else PAYLOAD1
    all {
      approval.exists,
      approval.state == Consumed,
      approvals' = approvals,
      prompts' = prompts,
      presented' = presented.set(id, payload),
      now' = now,
      nextId' = nextId,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  // Carrying out a consumed approval: every check made again. Here that is only the binding
  // of the presented payload to the record (the lease and trusted-owner checks of
  // `final_checks` belong to push_lease.qnt and are assumed to pass). A mismatch fails the
  // approval before anything is minted or dispatched; a match dispatches exactly the
  // presented payload.
  action dispatch(id: int): bool = {
    val approval = approvals.get(id)
    val payload = presented.get(id)
    all {
      approval.exists,
      approval.state == Consumed,
      if (not(GUARDED_BINDING) or payload == payloadOf(approval.record)) all {
        approvals' = approvals.set(id, { ...approval, state: Dispatched }),
        prompts' = prompts,
        presented' = presented,
        now' = now,
        nextId' = nextId,
        dispatches' = dispatches.set(id, dispatches.get(id) + 1),
        executed' = executed.union(Set({
          id: id, payload: payload, approvedDigest: approval.approvedDigest
        })),
      } else all {
        approvals' = approvals.set(id, { ...approval, state: Failed }),
        prompts' = prompts,
        presented' = presented,
        now' = now,
        nextId' = nextId,
        dispatches' = dispatches,
        executed' = executed,
      },
    }
  }

  // The dispatched push reaches GitHub.
  action finish(id: int): bool = {
    val approval = approvals.get(id)
    all {
      approval.exists,
      approval.state == Dispatched,
      approvals' = approvals.set(id, { ...approval, state: Pushed }),
      prompts' = prompts,
      presented' = presented,
      now' = now,
      nextId' = nextId,
      dispatches' = dispatches,
      executed' = executed,
    }
  }

  action step = any {
    create,
    tick,
    nondet slot = PROMPT_SLOTS.oneOf()
    nondet id = APPROVALS.oneOf()
    any {
      beginApproval(slot, id),
      consume(slot),
      deny(id),
      expireDue(id),
      dispatch(id),
      finish(id),
      tamper(id),
    },
  }

  val singleUse = APPROVALS.forall(id => dispatches.get(id) <= 1)

  val consumedOnlyWithRecordDigest = APPROVALS.forall(id =>
    approvals.get(id).approvedDigest == 0 or
      approvals.get(id).approvedDigest == recordDigest(approvals.get(id).record)
  )

  val consumedOnlyWhilePendingUnexpired = APPROVALS.forall(id =>
    not(approvals.get(id).settledAtConsume) and not(approvals.get(id).expiredAtConsume)
  )

  val executedMatchesApprovedRecord =
    executed.forall(ev => ev.payload == payloadOf(approvals.get(ev.id).record))

  val executedOnlyWithApprovedDigest =
    executed.forall(ev => ev.approvedDigest == recordDigest(approvals.get(ev.id).record))

  val atMostOnePendingPerBranch = APPROVALS
    .filter(id => approvals.get(id).exists and approvals.get(id).state == Pending)
    .size() <= 1
}

// The Gateway as it is: `consume` re-checks under the lock, and execution re-checks the binding.
module guarded {
  import step_up_approval(GUARDED_CONSUME = true, GUARDED_BINDING = true).*
}

// `consume` trusts the checks made before the owner's prompt: an approval denied, expired, or
// superseded while the prompt is under way, or one approved with another record's digest, is
// still consumed and dispatched. A second prompt competing for the same approval can consume
// it again after dispatch and dispatch it a second time, breaking `singleUse`.
module unguarded_consume {
  import step_up_approval(GUARDED_CONSUME = false, GUARDED_BINDING = true).*
}

// Execution trusts the stored bundle: a payload substituted after the approval is dispatched
// and pushed, although it is not the one the owner approved.
module unguarded_binding {
  import step_up_approval(GUARDED_CONSUME = true, GUARDED_BINDING = false).*
}
