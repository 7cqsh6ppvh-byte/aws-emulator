// SPDX-License-Identifier: CC0-1.0

//! Resolving a STRUCTURED LOGGING DESTINATION against the service that owns the log group
//! it names.
//!
//! `StructuredLogDestinations` is the log group a resource's logs are sent to, and the
//! model states what the value has to be: "To specify a log group, you must provide the
//! ARN for an existing log group. In this case, the format of the log group is as
//! follows: `arn:partition:logs:region-name:amazon-account-id:log-group:log-group-name:*`"
//! — an EXISTING group. So a write that names one resolves it against CloudWatch Logs
//! BEFORE anything of this service's own is minted or stored, and a request naming a
//! group that service reports absent is refused with the modelled
//! `InvalidRequestException` (HTTP 400) instead of leaving behind a resource whose logs
//! can never be delivered and whose caller was told its logging is wired up.
//!
//! Both readings that takes are the SHARED ones every service in this tree points a
//! destination with, not restated here: which log group an ARN names
//! ([`::service_common::cloudwatch_logs::log_group_of_arn`], which admits both published
//! forms of that ARN and resolves no group for a destination of any other kind) and
//! whether CloudWatch Logs holds that group in the Region asked
//! ([`::service_common::cloudwatch_logs::log_group_is_absent`], which puts the question
//! over the in-process callback with that service's own read and refuses only on its
//! answer — an emulator assembled without CloudWatch Logs to ask establishes nothing and
//! so refuses nothing).
//!
//! What is this service's own, and all this module holds, is the ENVELOPE it refuses with:
//! the modelled error and its text, as a TEMPLATE whose one variable part is the
//! destination the REQUEST carried — the value the caller has to fix — which is the same
//! exception `crate::state`'s header records for
//! [`crate::state::no_web_app_customization`].

use super::InvalidRequestException;

/// The refusal for a structured logging destination CloudWatch Logs reports no log group
/// for.
///
/// The fixed text is the service's own for this condition; the variable part is the
/// destination the request named, verbatim.
pub fn log_destination_not_found(destination: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: format!(
            "Unable to create logging. Log destination resource {destination} was not found"
        ),
    }
}

/// Refuse a structured logging destination CloudWatch Logs reports no log group for — and
/// only then.
///
/// Call it with NO guard of this service's store held: it awaits. `None` means the write
/// may proceed; a request that names no destination has none to resolve, and a value that
/// names no log group at all names none either — the modelled `Arn` constraints
/// (`len 20..1600`, pattern `^arn:\S+$`) are what the request boundary holds such a value
/// to.
pub async fn unresolvable_log_destination(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    destinations: &[String],
) -> Option<InvalidRequestException> {
    for destination in destinations {
        let Some(log_group) = ::service_common::cloudwatch_logs::log_group_of_arn(destination)
        else {
            continue;
        };
        if ::service_common::cloudwatch_logs::log_group_is_absent(ctx, region, log_group).await {
            return Some(log_destination_not_found(destination));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal's text: the fixed sentence, with the destination the request carried as
    /// its one variable part.
    #[test]
    fn a_refusal_names_the_destination_the_request_named() {
        for destination in [
            "arn:aws:logs:us-east-1:000000000000:log-group:absent-group:*",
            "arn:aws:logs:eu-west-2:111122223333:log-group:/aws/transfer/other:*",
        ] {
            let expected = format!(
                "Unable to create logging. Log destination resource {destination} was not found"
            );
            let actual = log_destination_not_found(destination).message;
            assert_eq!(
                actual, expected,
                "case {destination:?}: expected the message {expected:?}, got {actual:?}"
            );
        }
    }
}
