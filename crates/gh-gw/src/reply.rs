//! Reading the Gateway's answer: a [`Response`] when it carried the request out, an
//! [`ErrorResponse`] when it refused.

use github_gateway_protocol::{ErrorResponse, Response};
use serde_json::Value;

use crate::failure::Failure;

/// The Gateway's answer.
#[derive(Debug)]
pub(crate) enum Reply {
    /// The request was carried out.
    Done(Response),
    /// The request was refused, by the Gateway or by GitHub.
    Refused(ErrorResponse),
}

/// Parses a response line. A refusal carries `code`; a result carries `op` and `result`.
pub(crate) fn parse_reply(line: &[u8]) -> Result<Reply, Failure> {
    let value: Value = serde_json::from_slice(line).map_err(|error| unreadable(&error))?;
    if value.get("code").is_some() {
        serde_json::from_value(value)
            .map(Reply::Refused)
            .map_err(|error| unreadable(&error))
    } else {
        serde_json::from_value(value)
            .map(Reply::Done)
            .map_err(|error| unreadable(&error))
    }
}

fn unreadable(error: &serde_json::Error) -> Failure {
    Failure::local(format!("the Gateway's response is not readable: {error}"))
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::{ErrorCause, ErrorCode};

    use super::*;

    #[test]
    fn a_line_with_a_code_is_a_refusal_and_one_with_an_op_is_a_result() {
        let refused = parse_reply(br#"{"code":"not_found","message":"no such run"}"#).unwrap();
        let done = parse_reply(br#"{"op":"run.rerun_failed","result":{"run_id":7}}"#).unwrap();

        assert!(matches!(
            refused,
            Reply::Refused(error) if error.cause == ErrorCause::Gateway(ErrorCode::NotFound)
        ));
        assert!(matches!(done, Reply::Done(Response::RunRerunFailed(_))));
    }

    #[test]
    fn a_line_that_is_neither_is_a_local_failure() {
        let lines: [&[u8]; 3] = [
            b"not json",
            br#"{"op":"pr.merge","result":{}}"#,
            br#"{"code":"nope","message":"x"}"#,
        ];

        let failures = lines.map(|line| matches!(parse_reply(line), Err(Failure::Local(_))));

        assert_eq!(failures, [true; 3]);
    }
}
