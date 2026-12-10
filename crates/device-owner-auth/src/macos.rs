//! The `LocalAuthentication` call.

use std::sync::Mutex;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

use crate::AuthError;

/// What the reply block reports.
type Answer = Result<(), String>;

pub(crate) fn confirm(reason: &str, timeout: Duration) -> Result<(), AuthError> {
    let (sender, receiver) = sync_channel::<Answer>(1);
    let reply = reply_block(sender);
    #[expect(
        unsafe_code,
        reason = "LocalAuthentication is reached through Objective-C"
    )]
    // SAFETY: `+[LAContext new]` takes no arguments and returns a new, owned context.
    let context = unsafe { LAContext::new() };
    let reason = NSString::from_str(reason);
    #[expect(
        unsafe_code,
        reason = "LocalAuthentication is reached through Objective-C"
    )]
    // SAFETY: `context` and `reason` are live Objective-C objects for the call, and `reply` has
    // the signature the method declares, `void (^)(BOOL success, NSError *error)`. The method
    // copies the block, so it may be called after this function returns; it owns what it uses.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &reason,
            &reply,
        );
    }
    if let Ok(answer) = receiver.recv_timeout(timeout) {
        answer.map_err(AuthError::NotAuthenticated)
    } else {
        withdraw(&context);
        Err(AuthError::TimedOut)
    }
}

/// The block `LocalAuthentication` calls once with the outcome, on a queue of its own.
fn reply_block(sender: SyncSender<Answer>) -> RcBlock<dyn Fn(Bool, *mut NSError)> {
    let sender = Mutex::new(Some(sender));
    RcBlock::new(move |success: Bool, error: *mut NSError| deliver(&sender, success, error))
}

/// Sends the outcome the first time the block is called.
fn deliver(sender: &Mutex<Option<SyncSender<Answer>>>, success: Bool, error: *mut NSError) {
    let answer = if success.as_bool() {
        Ok(())
    } else {
        Err(describe(error))
    };
    if let Some(sender) = sender.lock().ok().and_then(|mut sender| sender.take()) {
        // The receiver is gone only after a timeout, when nobody waits for the answer.
        let _ = sender.send(answer);
    }
}

/// The system's description of why authentication failed.
fn describe(error: *mut NSError) -> String {
    #[expect(unsafe_code, reason = "the error arrives as a raw Objective-C pointer")]
    // SAFETY: `LocalAuthentication` passes either null or an `NSError` that lives for the duration
    // of the reply block, which is where this runs.
    let error = unsafe { error.as_ref() };
    error.map_or_else(
        || "no reason given".to_owned(),
        |error| error.localizedDescription().to_string(),
    )
}

/// Withdraws the prompt of `context`, so an unanswered prompt does not linger.
fn withdraw(context: &LAContext) {
    #[expect(
        unsafe_code,
        reason = "LocalAuthentication is reached through Objective-C"
    )]
    // SAFETY: `context` is a live `LAContext`; `invalidate` takes no arguments.
    unsafe {
        context.invalidate();
    }
}
