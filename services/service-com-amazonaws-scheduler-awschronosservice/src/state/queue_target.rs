// SPDX-License-Identifier: CC0-1.0

//! WHAT a QUEUE target's templated parameters have to state: the message group a FIFO
//! queue requires, and which only a FIFO queue takes.
//!
//! `SqsParameters` is "the templated target type for the Amazon SQS `SendMessage` API
//! operation. Contains the message group ID to use when the target is a FIFO queue", and
//! its single member `MessageGroupId` is "the FIFO message group ID to use as the target"
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#SqsParameters")`). So the
//! block states ONE value and that value belongs to ONE kind of queue:
//!
//! * a FIFO queue's `SendMessage` is made with a message group — Amazon SQS refuses a send
//!   that names none ("if you do not provide a `MessageGroupId` when sending a message to a
//!   FIFO queue, the action fails", `SendMessageRequest$MessageGroupId`) — so a schedule
//!   pointed at one that states no group could never deliver an occurrence;
//! * a standard queue's `SendMessage` takes no FIFO group in the ordering sense at all, so a
//!   schedule pointed at one that states a group states a value its own invocation has
//!   nothing to do with.
//!
//! Both are a requirement about TWO members together — the target's own `Arn` and the
//! parameters it carries — which no boundary walk over one member can state, so it is this
//! service's own check, made when the schedule is WRITTEN and before anything is persisted
//! ([`queue_target_parameters_violation`]): the write that disagrees with its target's kind
//! is refused rather than stored as a schedule that could never deliver, or one carrying a
//! value nothing would ever read.
//!
//! WHICH queue a target names is its ARN, read through the one caller-supplied-ARN parse
//! this tree keeps (`::service_common::arn`): the vendor says the target is a queue at all —
//! the same namespace constant an occurrence of a queue target is dispatched by
//! ([`super::invocation`]) — and the resource field is the queue's NAME, whose `.fifo`
//! suffix is what makes a queue a FIFO one ("a FIFO queue name must end with the `.fifo`
//! suffix", Amazon SQS `CreateQueue`). A target of any other kind carries no queue and is
//! untouched here, and so is a UNIVERSAL target, whose ARN names this service and an API
//! operation of its own ([`super::universal_target`]) and whose `Input` already IS that
//! call's request. WHETHER a target may carry the block at all is the rule beside this one
//! ([`super::target_parameters`]), which both writing operations apply first: a block
//! belonging to another service is refused as unsupported before anything here is asked.
//!
//! One concern, shared by the two operations that WRITE a schedule: both carry `Target`, so
//! an update cannot move a stored schedule onto parameters a create would have refused.
//!
//! The refusal is the 400 `ValidationException` the whole write surface takes for a request
//! it will not store. Its sentence names the member at fault, which is the one thing a
//! caller needs in order to correct the request: the parameters the target requires and the
//! write states no value in ([`parameters_must_be_specified`]), or the member that means
//! nothing for the queue it was stated for ([`parameters_not_valid`]).

use crate::ops::types::Target;

use super::invocation::SQS_ARN_NAMESPACE;

/// The suffix that makes a queue name a FIFO queue's: "a FIFO queue name must end with the
/// `.fifo` suffix" (Amazon SQS `CreateQueue`, `QueueName`), which is the only thing a queue's
/// ARN says about its kind.
const FIFO_QUEUE_NAME_SUFFIX: &str = ".fifo";

/// `Target`'s own member name for the queue block, as the API spells it and as a caller
/// wrote it in the request.
const SQS_PARAMETERS_MEMBER: &str = "SqsParameters";

/// `SqsParameters`' own member name for the message group, as the API spells it.
const MESSAGE_GROUP_ID_MEMBER: &str = "MessageGroupId";

/// How this service states parameters the target REQUIRES and the write states no value in.
///
/// `member` is the block as the API spells it: what the caller has to supply for a target of
/// that kind to be deliverable at all.
fn parameters_must_be_specified(member: &str) -> String {
    format!(
        "Parameters not valid due to the following reason: Parameters {member} must be specified."
    )
}

/// How this service states a parameter that means nothing for the target it was stated for:
/// it names the member, and nothing of its value — the objection is to the member standing
/// on this target at all.
fn parameters_not_valid(member: &str) -> String {
    format!("Parameters {member} not valid for the target.")
}

/// Whether `resource` — a queue ARN's resource field, which is the queue's name — names a
/// FIFO queue.
fn is_fifo_queue_name(resource: &str) -> bool {
    resource.ends_with(FIFO_QUEUE_NAME_SUFFIX)
}

/// Refuse a QUEUE target whose message group disagrees with the kind of queue its ARN names:
/// a FIFO queue's target that states no `MessageGroupId`, and a standard queue's target that
/// states one. `None` for a queue target whose parameters agree with its queue, and for every
/// target that names no queue.
///
/// A target whose `Arn` is no ARN names no queue here and is left to the ARN-form rule
/// ([`super::target_arn::target_arn_violation`]), which both writing operations apply first.
pub(crate) fn queue_target_parameters_violation(target: &Target) -> Option<String> {
    let parsed = ::service_common::arn::parse(&target.arn)?;
    if parsed.vendor != SQS_ARN_NAMESPACE {
        return None;
    }
    // A block that states no group states no message group, so the write supplies none
    // whether it carried the block or left it out.
    let states_a_group = target
        .sqs_parameters
        .as_ref()
        .and_then(|parameters| parameters.message_group_id.as_deref())
        .is_some();
    match (is_fifo_queue_name(parsed.resource), states_a_group) {
        (true, false) => Some(parameters_must_be_specified(SQS_PARAMETERS_MEMBER)),
        (false, true) => Some(parameters_not_valid(MESSAGE_GROUP_ID_MEMBER)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! The rule this module owns, over the kinds of queue and the parameters a target may
    //! state rather than the one pair a report cited. The same rule is driven through real
    //! requests, on both operations that write a schedule, in
    //! `tests/all/queue_target_message_group.rs`.

    use super::*;
    use crate::ops::types::SqsParameters;

    /// A target naming `arn`, carrying `parameters`.
    fn target(arn: &str, parameters: Option<SqsParameters>) -> Target {
        Target {
            arn: arn.to_string(),
            role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
            sqs_parameters: parameters,
            ..Target::default()
        }
    }

    /// The parameter blocks a queue target may carry, as (case, the block, whether it states
    /// a message group).
    fn parameter_blocks() -> Vec<(&'static str, Option<SqsParameters>, bool)> {
        vec![
            ("no parameters at all", None, false),
            (
                "parameters stating no group",
                Some(SqsParameters {
                    message_group_id: None,
                }),
                false,
            ),
            (
                "parameters stating a group",
                Some(SqsParameters {
                    message_group_id: Some("tenant-a".to_string()),
                }),
                true,
            ),
        ]
    }

    /// A queue target states a message group exactly when its queue is a FIFO one, whatever
    /// the queue is named, in whatever partition, Region and account.
    #[test]
    fn a_message_group_stands_only_on_a_fifo_queue() {
        // (case, the target ARN, whether the queue it names is a FIFO one)
        let queues: [(&str, &str, bool); 8] = [
            ("a standard queue", "arn:aws:sqs:eu-west-2:000000000000:orders", false),
            (
                "a FIFO queue",
                "arn:aws:sqs:eu-west-2:000000000000:orders.fifo",
                true,
            ),
            (
                "a FIFO queue in another partition",
                "arn:aws-cn:sqs:cn-north-1:000000000000:orders.fifo",
                true,
            ),
            (
                "a FIFO queue of another account",
                "arn:aws:sqs:us-east-1:111122223333:nightly-roll-up.fifo",
                true,
            ),
            (
                // The suffix makes the kind, so one carried anywhere but at the end does
                // not: `.fifo` has to END the name.
                "a standard queue whose name merely carries .fifo inside it",
                "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.archive",
                false,
            ),
            (
                "a standard queue whose name ends in the suffix's letters only",
                "arn:aws:sqs:eu-west-2:000000000000:orders-fifo",
                false,
            ),
            (
                // Nothing but the suffix: still a FIFO queue name.
                "a FIFO queue named nothing but the suffix",
                "arn:aws:sqs:eu-west-2:000000000000:.fifo",
                true,
            ),
            (
                "a FIFO queue whose name carries the suffix twice",
                "arn:aws:sqs:eu-west-2:000000000000:orders.fifo.fifo",
                true,
            ),
        ];

        for (queue_case, arn, fifo) in queues {
            for (block_case, parameters, states_a_group) in parameter_blocks() {
                let case = format!("{queue_case} with {block_case}");
                let refusal = queue_target_parameters_violation(&target(arn, parameters));
                let expected = match (fifo, states_a_group) {
                    (true, false) => Some(parameters_must_be_specified(SQS_PARAMETERS_MEMBER)),
                    (false, true) => Some(parameters_not_valid(MESSAGE_GROUP_ID_MEMBER)),
                    _ => None,
                };
                assert_eq!(
                    refusal, expected,
                    "case {case:?}: expected {expected:?} for {arn:?}, got {refusal:?}"
                );
            }
        }
    }

    /// A target that names no QUEUE is subject to nothing here, whatever it states — a
    /// universal target included, whose ARN names this service and whose `Input` is its own
    /// request.
    #[test]
    fn a_target_that_names_no_queue_is_admitted() {
        let rows: [(&str, &str); 6] = [
            (
                "a function",
                "arn:aws:lambda:eu-west-2:000000000000:function:fn",
            ),
            (
                "a state machine",
                "arn:aws:states:eu-west-2:000000000000:stateMachine:sm",
            ),
            ("a topic", "arn:aws:sns:eu-west-2:000000000000:orders.fifo"),
            (
                "a cluster",
                "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly",
            ),
            (
                "a universal target",
                "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
            ),
            // A value that is no ARN names no queue: its own refusal is the ARN's form.
            ("a value that is no ARN", "orders.fifo"),
        ];
        for (case, arn) in rows {
            for (block_case, parameters, _) in parameter_blocks() {
                let case = format!("{case} with {block_case}");
                let refusal = queue_target_parameters_violation(&target(arn, parameters));
                assert!(
                    refusal.is_none(),
                    "case {case:?}: expected it admitted, got {refusal:?}"
                );
            }
        }
    }
}
