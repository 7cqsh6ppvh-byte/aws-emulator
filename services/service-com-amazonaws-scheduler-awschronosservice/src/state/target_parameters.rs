// SPDX-License-Identifier: CC0-1.0

//! WHICH templated parameter block a target may carry: the block's own API operation and
//! the target's own ARN have to name the same service.
//!
//! `Target` is "the schedule's target. EventBridge Scheduler supports templated target that
//! invoke common API operations, as well as universal targets … You can only specify one
//! templated or universal target for a schedule."
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#Target")`). Each templated
//! block the structure declares states, in its own documentation, the ONE API operation it
//! templates, and so the one service whose resource the schedule has to be pointed at for
//! that block to mean anything:
//!
//! | member | the API operation it templates |
//! |---|---|
//! | `EcsParameters` | Amazon ECS `RunTask` |
//! | `EventBridgeParameters` | EventBridge `PutEvents` |
//! | `EventBridgePutEventsV2Parameters` | EventBridge event bus v2 `PutEvents` |
//! | `EventBridgePutRawEventsParameters` | EventBridge event bus v2 `PutRawEvents` |
//! | `KinesisParameters` | Amazon Kinesis `PutRecord` |
//! | `SageMakerPipelineParameters` | Amazon SageMaker `StartPipelineExecution` |
//! | `SqsParameters` | Amazon SQS `SendMessage` |
//!
//! WHICH of those operations an occurrence makes is decided by `Target$Arn` — the resource
//! the schedule delivers to — so a block whose operation belongs to another service
//! describes a call this schedule will never make: the parameters would be stored and then
//! ignored for ever. The requirement is therefore about TWO members together (the ARN and
//! the block), which no boundary walk over one member can state, so it is this service's own
//! check, made when the schedule is WRITTEN and before anything is persisted
//! ([`target_parameters_violation`]).
//!
//! The service a target's ARN names is its VENDOR field, read through the one
//! caller-supplied-ARN parse this tree keeps (`::service_common::arn::vendor`) and compared
//! against the namespace constants this crate already keeps beside each templated target's
//! own module ([`super::ecs_run_task`], [`super::event_bridge_target`],
//! [`super::kinesis_stream`], [`super::sagemaker_pipeline`], [`super::invocation`]), so a
//! block's service cannot drift from the service an occurrence of that target calls. The
//! ARN's FORM is already settled by then ([`super::target_arn`]), so a value that is no ARN
//! never reaches this rule. A UNIVERSAL target's ARN names this service and an API operation
//! of its own (`arn:aws:scheduler:::aws-sdk:<service>:<operation>`,
//! [`super::universal_target`]), so it matches no templated block's service and carries
//! none: a universal target is the alternative to a templated one, not a target that takes
//! templated parameters.
//!
//! One concern, shared by the two operations that WRITE a schedule: both carry `Target`, so
//! an update cannot move a stored schedule onto a parameter block a create would have
//! refused.
//!
//! The refusal is the 400 `ValidationException` the whole write surface takes for a request
//! it will not store, and its sentence names the block that does not belong — the one thing
//! a caller needs in order to correct the request ([`parameters_not_supported`]).

use crate::ops::types::Target;

use super::ecs_run_task::ECS_ARN_NAMESPACE;
use super::event_bridge_target::EVENTS_ARN_NAMESPACE;
use super::invocation::SQS_ARN_NAMESPACE;
use super::kinesis_stream::KINESIS_ARN_NAMESPACE;
use super::sagemaker_pipeline::SAGEMAKER_ARN_NAMESPACE;

/// How this service states a templated parameter block carried by a target whose ARN names
/// another service's resource: it names the block, and nothing of the block's contents —
/// the objection is to the block being there at all.
///
/// `member` is the block as the API spells it (`Target`'s own member name), which is how a
/// caller wrote it in the request.
fn parameters_not_supported(member: &str) -> String {
    format!("Parameters {member} not supported for the target.")
}

/// The templated blocks the request carried, as (the member name the API spells it with, the
/// ARN vendor of the service whose API operation it templates), in the order `Target`
/// declares them.
///
/// The vendor of each is the one statement of that namespace this crate already keeps beside
/// the module that resolves such a target, so a block's service cannot drift from the service
/// an occurrence of that target actually calls.
///
/// Read off the one `Target` the request built, so a block the caller omitted is not here at
/// all and nothing is said about it.
fn stated_blocks(target: &Target) -> Vec<(&'static str, &'static str)> {
    [
        (
            target.ecs_parameters.is_some(),
            ("EcsParameters", ECS_ARN_NAMESPACE),
        ),
        (
            target.event_bridge_parameters.is_some(),
            ("EventBridgeParameters", EVENTS_ARN_NAMESPACE),
        ),
        (
            target.event_bridge_put_events_v2_parameters.is_some(),
            ("EventBridgePutEventsV2Parameters", EVENTS_ARN_NAMESPACE),
        ),
        (
            target.event_bridge_put_raw_events_parameters.is_some(),
            ("EventBridgePutRawEventsParameters", EVENTS_ARN_NAMESPACE),
        ),
        (
            target.kinesis_parameters.is_some(),
            ("KinesisParameters", KINESIS_ARN_NAMESPACE),
        ),
        (
            target.sage_maker_pipeline_parameters.is_some(),
            ("SageMakerPipelineParameters", SAGEMAKER_ARN_NAMESPACE),
        ),
        (
            target.sqs_parameters.is_some(),
            ("SqsParameters", SQS_ARN_NAMESPACE),
        ),
    ]
    .into_iter()
    .filter_map(|(stated, block)| stated.then_some(block))
    .collect()
}

/// Refuse a target carrying a templated parameter block whose API operation belongs to a
/// service other than the one its ARN names; `None` for a target whose blocks all template
/// a call on the resource it points at, and for one carrying no templated block at all.
///
/// The first such block in the order `Target` declares its members is the one reported: a
/// refusal states one objection, and the declaration order is the only order the request
/// itself can be read in.
///
/// A target whose `Arn` is no ARN names no service here and is left to the ARN-form rule
/// ([`super::target_arn::target_arn_violation`]), which both writing operations apply first.
pub(crate) fn target_parameters_violation(target: &Target) -> Option<String> {
    let vendor = ::service_common::arn::vendor(&target.arn)?;
    stated_blocks(target)
        .into_iter()
        .find(|(_, templates)| *templates != vendor)
        .map(|(member, _)| parameters_not_supported(member))
}

#[cfg(test)]
mod tests {
    //! The rule this module owns, over every templated block of this model rather than the
    //! one a report cited. The same rule is driven through real requests, on both
    //! operations that write a schedule, in `tests/all/templated_target_parameters.rs`.

    use super::*;
    use crate::ops::types::{
        EcsParameters, EventBridgeParameters, EventBridgePutEventsV2Parameters,
        EventBridgePutRawEventsParameters, KinesisParameters, SageMakerPipelineParameters,
        SqsParameters,
    };

    /// A target naming `arn`, with no templated block.
    fn target(arn: &str) -> Target {
        Target {
            arn: arn.to_string(),
            role_arn: "arn:aws:iam::000000000000:role/r".to_string(),
            ..Target::default()
        }
    }

    /// Each templated block of this model, applied to a target: the member name the API
    /// spells it with, an ARN whose service that block templates a call on, and how the
    /// block is put on a target.
    #[allow(clippy::type_complexity)]
    fn blocks() -> Vec<(&'static str, &'static str, fn(&mut Target))> {
        vec![
            (
                "EcsParameters",
                "arn:aws:ecs:eu-west-2:000000000000:cluster/nightly",
                (|target: &mut Target| {
                    target.ecs_parameters = Some(EcsParameters {
                        task_definition_arn: "arn:aws:ecs:eu-west-2:000000000000:task-definition/t:1"
                            .to_string(),
                        ..EcsParameters::default()
                    });
                }) as fn(&mut Target),
            ),
            (
                "EventBridgeParameters",
                "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                |target: &mut Target| {
                    target.event_bridge_parameters = Some(EventBridgeParameters {
                        detail_type: "Roll-Up".to_string(),
                        source: "orders.nightly".to_string(),
                    });
                },
            ),
            (
                "EventBridgePutEventsV2Parameters",
                "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                |target: &mut Target| {
                    target.event_bridge_put_events_v2_parameters =
                        Some(EventBridgePutEventsV2Parameters {
                            detail_type: "Roll-Up".to_string(),
                            source: "orders.nightly".to_string(),
                        });
                },
            ),
            (
                "EventBridgePutRawEventsParameters",
                "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                |target: &mut Target| {
                    target.event_bridge_put_raw_events_parameters =
                        Some(EventBridgePutRawEventsParameters { metadata: None });
                },
            ),
            (
                "KinesisParameters",
                "arn:aws:kinesis:eu-west-2:000000000000:stream/s",
                |target: &mut Target| {
                    target.kinesis_parameters = Some(KinesisParameters {
                        partition_key: "pk".to_string(),
                    });
                },
            ),
            (
                "SageMakerPipelineParameters",
                "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/p",
                |target: &mut Target| {
                    target.sage_maker_pipeline_parameters = Some(SageMakerPipelineParameters {
                        pipeline_parameter_list: None,
                    });
                },
            ),
            (
                "SqsParameters",
                "arn:aws:sqs:eu-west-2:000000000000:q.fifo",
                |target: &mut Target| {
                    target.sqs_parameters = Some(SqsParameters {
                        message_group_id: Some("orders".to_string()),
                    });
                },
            ),
        ]
    }

    /// Every templated block stands on the target whose ARN names the service its own API
    /// operation belongs to, and on no other — including a UNIVERSAL target, which names
    /// this service and takes no templated parameters.
    #[test]
    fn a_block_stands_only_on_the_target_its_api_operation_belongs_to() {
        const UNIVERSAL: &str = "arn:aws:scheduler:::aws-sdk:sqs:sendMessage";
        for (member, own_arn, apply) in blocks() {
            let mut admitted = target(own_arn);
            apply(&mut admitted);
            let refusal = target_parameters_violation(&admitted);
            assert!(
                refusal.is_none(),
                "case {member:?} on {own_arn:?}: expected it admitted, got {refusal:?}"
            );

            // Every OTHER target of the table, plus a universal one: the block templates a
            // call on none of them.
            let others = blocks()
                .into_iter()
                .map(|(_, arn, _)| arn)
                .chain([UNIVERSAL])
                .filter(|arn| {
                    ::service_common::arn::vendor(arn)
                        != ::service_common::arn::vendor(own_arn)
                });
            for other in others {
                let mut refused = target(other);
                apply(&mut refused);
                let refusal = target_parameters_violation(&refused);
                assert_eq!(
                    refusal.as_deref(),
                    Some(parameters_not_supported(member).as_str()),
                    "case {member:?} on {other:?}: expected the block refused, got {refusal:?}"
                );
            }
        }
    }

    /// A target carrying no templated block at all is subject to nothing here, whatever it
    /// names, and the members every target kind may carry are not templated blocks.
    #[test]
    fn a_target_with_no_templated_block_is_admitted() {
        let rows: [(&str, &str); 4] = [
            ("a queue", "arn:aws:sqs:eu-west-2:000000000000:q"),
            (
                "a function",
                "arn:aws:lambda:eu-west-2:000000000000:function:fn",
            ),
            (
                "a state machine",
                "arn:aws:states:eu-west-2:000000000000:stateMachine:sm",
            ),
            (
                "a universal target",
                "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
            ),
        ];
        for (case, arn) in rows {
            let mut bare = target(arn);
            bare.input = Some("{}".to_string());
            let refusal = target_parameters_violation(&bare);
            assert!(
                refusal.is_none(),
                "case {case:?}: expected it admitted, got {refusal:?}"
            );
        }
    }
}
