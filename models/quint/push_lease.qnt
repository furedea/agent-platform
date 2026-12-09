// A lease-guarded push through the GitHub Gateway (`git.push`, crates/github-gateway/src/operations/push.rs).
//
// An agent asks for a push with a lease: where it expects the remote branch to be, or that the
// branch does not exist. The Gateway syncs its mirror, refuses a push whose lease does not match
// the mirror's tip, runs its slower checks, and pushes with `--force-with-lease` on the tip it saw.
// Others (people, other tools) can move or delete the branch at any moment, and several requests
// can be under way at once.
//
// Property: a push the Gateway reports as done replaced exactly the commit its lease named, so an
// agent never overwrites work it has not seen.
module push_lease {
  // Whether the push compares and swaps on the tip the Gateway saw, as `--force-with-lease` does.
  // `false` models a plain forced push, to show that the invariant can fail.
  const GUARDED: bool

  // Commits, and NONE for a branch that does not exist.
  pure val NONE = 0
  pure val COMMITS = Set(1, 2, 3)
  pure val TIPS = COMMITS.union(Set(NONE))
  pure val REQUESTS = Set(1, 2)

  type Phase = Received | Checked | Pushed | Refused
  type Request = { lease: int, newOid: int, seen: int, phase: Phase }
  // One push the Gateway reported as done: what the remote held just before it, and the lease.
  type Done = { replaced: int, lease: int }

  var remote: int
  var requests: int -> Request
  var done: Set[Done]

  action init = all {
    remote' = NONE,
    nondet leases = REQUESTS.setOfMaps(TIPS).oneOf()
    nondet newOids = REQUESTS.setOfMaps(COMMITS).oneOf()
    requests' = REQUESTS.mapBy(id => {
      lease: leases.get(id), newOid: newOids.get(id), seen: NONE, phase: Received
    }),
    done' = Set(),
  }

  // Someone other than the Gateway moves or deletes the branch.
  action otherWrite = all {
    nondet tip = TIPS.oneOf()
    remote' = tip,
    requests' = requests,
    done' = done,
  }

  // The Gateway syncs its mirror and checks the lease against the tip it sees.
  action syncAndCheckLease(id: int): bool = {
    val request = requests.get(id)
    all {
      request.phase == Received,
      val phase = if (request.lease == remote) Checked else Refused
      requests' = requests.set(id, { ...request, seen: remote, phase: phase }),
      remote' = remote,
      done' = done,
    }
  }

  // After its slower checks, the Gateway pushes. With the guard, the remote takes the push only
  // while the branch is still where the Gateway saw it; otherwise git reports stale info.
  action push(id: int): bool = {
    val request = requests.get(id)
    all {
      request.phase == Checked,
      if (not(GUARDED) or remote == request.seen) all {
        remote' = request.newOid,
        requests' = requests.set(id, { ...request, phase: Pushed }),
        done' = done.union(Set({ replaced: remote, lease: request.lease })),
      } else all {
        remote' = remote,
        requests' = requests.set(id, { ...request, phase: Refused }),
        done' = done,
      },
    }
  }

  action step = any {
    otherWrite,
    nondet id = REQUESTS.oneOf()
    any { syncAndCheckLease(id), push(id) },
  }

  // Every push reported as done replaced the commit its lease named.
  val leaseHonored = done.forall(push => push.replaced == push.lease)
}

// The Gateway as it is: pushes compare and swap on the tip it saw.
module guarded {
  import push_lease(GUARDED = true).*
}

// A plain forced push, which an `otherWrite` between the check and the push defeats.
module unguarded {
  import push_lease(GUARDED = false).*
}
