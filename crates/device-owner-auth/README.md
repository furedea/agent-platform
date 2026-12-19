# device-owner-auth

Asks the owner at a macOS device to confirm an action with the system authentication prompt,
`LAContext.evaluatePolicy(.deviceOwnerAuthentication)` of LocalAuthentication: Touch ID where the
Mac has it, the account password otherwise. The GitHub Gateway's device implementation of
`OwnerVerifier` uses it for workflow pushes and for Issue edits adding `agent:run`.

`confirm(reason, timeout)` blocks until the owner confirms, the prompt fails, or the timeout
withdraws it. Outside macOS it reports that it cannot ask.

This is the only crate of the workspace with unsafe code, for the Objective-C calls; why, and how
it is fenced in, is in
[ADR-0003](../../docs/adr/0003_owner_verification_with_local_authentication.md). The prompt needs
a logged-in user session, so it has no automated test; `github-gateway check-owner-auth` shows it
once.
