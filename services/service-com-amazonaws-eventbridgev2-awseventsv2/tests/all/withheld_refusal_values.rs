// SPDX-License-Identifier: CC0-1.0

//! Which half of a constraint clause this service states, read where a client reads it:
//! off the `rpcv2Cbor` wire.
//!
//! RULE: a clause of the constraint envelope names the member it refused, the requirement
//! that member broke and the value the request submitted — EXCEPT where the model marks
//! that value as one the service does not disclose. A member the model marks `@sensitive`,
//! on the member itself or on the structure its value sits inside, is stated with NO value
//! at all: `Value at '<member path>' failed to satisfy constraint: <requirement>`, and
//! neither the submitted bytes nor any rendering of them (a prefix, an elision marker, a
//! byte count) appears anywhere in the response. Every other member keeps the value half,
//! which is the one place a caller is told what to fix.
//!
//! The rows span that class rather than one recorded request: they differ along WHERE the
//! trait sits (on the member, on the structure the member's value is inside), along the
//! depth the clause is reported at (a top-level member, a member two structures down, a
//! member inside a list element), along the operation (`CreateSubscriber` and
//! `UpdateSubscriber`), and along the control side — two members of the same operations
//! that the model marks nothing on, whose clauses still quote what was sent.
//!
//! Nothing here waits on the wall clock: every row is decided from the request alone,
//! before any resource is resolved, so no row creates anything or polls for anything. The
//! wire harness, the input builders and the refusal decoder are
//! `modelled_input_refusal.rs`'s, reused rather than copied.

use engine::InMemoryEngine;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::types::{
    Filter, FilterConfiguration, JsonataConfiguration, SqsParameters, Transformer,
    UniversalTargetParameters, UpdateInvokeConfiguration, UpdateSubscriberInput,
};
use eventsv2::ops::update_subscriber::UpdateSubscriber;

use crate::modelled_input_refusal::{
    clause, constraint_envelope, create_subscriber, encoded, refusal, rendered, with_client_token,
    Wire, INVALID_INPUT_EXCEPTION,
};

/// The status `InvalidInputException`'s own `@httpError` declares.
const INVALID_INPUT_STATUS: u16 = 400;

/// A `SubscriberArn` of the modelled form, for the update rows. Nothing below resolves it:
/// a constraint refusal is decided from the request alone, ahead of any lookup.
const SUBSCRIBER_ARN: &str =
    "arn:aws:events:us-west-2:000000000000:subscriber/withheld/abcdefghijklmnopqrstuvwxy";

/// A target of the universal (`aws-sdk`) form, which is the target
/// `UniversalTargetParameters` belongs to.
/// Source: `smithy_query(query="shape", shape="InvokeConfiguration")` — `TargetArn`'s doc.
const UNIVERSAL_TARGET_ARN: &str = "arn:aws:events:::aws-sdk:sqs:sendMessage";

/// The role an update's `InvokeConfiguration` names: `UpdateInvokeConfiguration$RoleArn`
/// is `@required`, so a row stating that member states a well-formed role too and is
/// refused for the member it is about and nothing else.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/withheld-delivery";

/// `JsonataConfiguration$Expression`'s modelled `@length` maximum. The structure itself is
/// `@sensitive`.
/// Source: `smithy_query(query="shape", shape="JsonataConfiguration")`.
const EXPRESSION_MAX: usize = 8192;

/// `UniversalTargetParameters$Input`'s modelled `@length` maximum. That structure is
/// `@sensitive` too.
/// Source: `smithy_query(query="shape", shape="UniversalTargetParameters")`.
const UNIVERSAL_INPUT_MAX: usize = 262_144;

/// `Filter$Pattern`'s modelled `@length` maximum. The member carries `@sensitive` itself,
/// and targets a shape that carries it as well.
/// Source: `smithy_query(query="shape", shape="Filter")`.
const FILTER_PATTERN_MAX: usize = 4096;

/// `SqsParameters$MessageGroupId`'s modelled `@length` maximum. `SqsParameters` is
/// `@sensitive`.
/// Source: `smithy_query(query="shape", shape="SqsParameters")`.
const MESSAGE_GROUP_ID_MAX: usize = 8192;

/// `SubscriberName`'s modelled `@length` maximum. The shape carries no `@sensitive`.
/// Source: `smithy_query(query="shape", shape="SubscriberName")`.
const SUBSCRIBER_NAME_MAX: usize = 256;

/// `Description`'s modelled `@length` maximum. That shape carries no `@sensitive` either.
/// Source: `smithy_query(query="shape", shape="Description")`.
const DESCRIPTION_MAX: usize = 512;

/// The requirement clause of a `@length` maximum, as the framework words it.
fn at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The clause of a member whose value the refusal WITHHOLDS: the member and the
/// requirement, and no value half at all.
fn withheld_clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// A JSONata expression of exactly `length` characters, in the `{% … %}` form
/// `JsonataConfiguration$Expression`'s own `@pattern` requires, so a row past the `@length`
/// maximum breaks that bound and nothing else.
fn jsonata_expression(length: usize) -> String {
    let wrapper = "{%  %}";
    format!("{{% {} %}}", "j".repeat(length - wrapper.len()))
}

/// An event pattern of exactly `length` bytes: a JSON object comparing one field to one
/// padded value, which is the form `Filter$Pattern` documents.
fn event_pattern(length: usize) -> String {
    let envelope = r#"{"marker":[""]}"#;
    format!(
        r#"{{"marker":["{}"]}}"#,
        "p".repeat(length - envelope.len())
    )
}

/// The members one request states, as a row names them.
enum Member {
    /// `Transformer.JsonataConfiguration.Expression`.
    Expression(String),
    /// `InvokeConfiguration.UniversalTargetParameters.Input`.
    UniversalInput(String),
    /// One `FilterConfiguration.Filters` element's `Pattern`.
    FilterPattern(String),
    /// `InvokeConfiguration.SqsParameters.MessageGroupId`.
    MessageGroupId(String),
    /// The subscriber's own `Name`.
    Name(String),
    /// The subscriber's own `Description`.
    Description(String),
}

/// The body of a `CreateSubscriber` stating `member` and nothing else out of the ordinary.
fn create_body(member: &Member) -> Vec<u8> {
    let mut input = create_subscriber("withheld-subject", &bus_arn(), None);
    match member {
        Member::Expression(expression) => {
            input.transformer = Some(Transformer {
                r#type: Some("JSONATA".to_string()),
                jsonata_configuration: Some(JsonataConfiguration {
                    expression: expression.clone(),
                }),
            });
        }
        Member::UniversalInput(text) => {
            input.invoke_configuration.target_arn = UNIVERSAL_TARGET_ARN.to_string();
            input.invoke_configuration.universal_target_parameters =
                Some(UniversalTargetParameters {
                    input: text.clone(),
                    invocation_timeout_seconds: None,
                });
        }
        Member::FilterPattern(pattern) => {
            input.filter_configuration = Some(FilterConfiguration {
                language: None,
                filters: Some(vec![Filter {
                    pattern: pattern.clone(),
                    scope: "DATA".to_string(),
                }]),
            });
        }
        Member::MessageGroupId(group) => {
            input.invoke_configuration.sqs_parameters = Some(SqsParameters {
                message_group_id: Some(group.clone()),
                ..Default::default()
            });
        }
        Member::Name(name) => input.name = name.clone(),
        Member::Description(description) => input.description = Some(description.clone()),
    }
    encoded::<CreateSubscriber<InMemoryEngine>>(&with_client_token(input))
}

/// The body of an `UpdateSubscriber` stating `member`.
fn update_body(member: &Member) -> Vec<u8> {
    let mut input = UpdateSubscriberInput {
        subscriber_arn: SUBSCRIBER_ARN.to_string(),
        ..Default::default()
    };
    match member {
        Member::Expression(expression) => {
            input.transformer = Some(Transformer {
                r#type: Some("JSONATA".to_string()),
                jsonata_configuration: Some(JsonataConfiguration {
                    expression: expression.clone(),
                }),
            });
        }
        Member::UniversalInput(text) => {
            input.invoke_configuration = Some(UpdateInvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                universal_target_parameters: Some(UniversalTargetParameters {
                    input: text.clone(),
                    invocation_timeout_seconds: None,
                }),
                ..Default::default()
            });
        }
        Member::FilterPattern(pattern) => {
            input.filter_configuration = Some(FilterConfiguration {
                language: None,
                filters: Some(vec![Filter {
                    pattern: pattern.clone(),
                    scope: "DATA".to_string(),
                }]),
            });
        }
        Member::MessageGroupId(group) => {
            input.invoke_configuration = Some(UpdateInvokeConfiguration {
                role_arn: ROLE_ARN.to_string(),
                sqs_parameters: Some(SqsParameters {
                    message_group_id: Some(group.clone()),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        Member::Name(_) => unreachable!("UpdateSubscriberRequest declares no Name"),
        Member::Description(description) => input.description = Some(description.clone()),
    }
    encoded::<UpdateSubscriber<InMemoryEngine>>(&input)
}

/// A well-formed `EventBusArn`. Nothing below resolves it either.
fn bus_arn() -> String {
    "arn:aws:events:us-west-2:000000000000:event-busv2/withheld/abcdefghijklmnopqrstuvwxy"
        .to_string()
}

/// RULE over both operations that take these members: the clause of a `@sensitive` member
/// states no value, the clause of every other member states the value as submitted, and
/// the envelope, the member path and the requirement are the same either way.
#[tokio::test]
async fn a_sensitive_members_clause_states_no_value() {
    let wire = Wire::new();

    // (case, the member the request states, the member path the clause names, the
    //  requirement, whether the value half is withheld)
    let rows: Vec<(&str, Member, &str, String, bool)> = vec![
        (
            // The trait is on the structure the value sits inside, two levels down.
            "a transformer expression past its maximum",
            Member::Expression(jsonata_expression(EXPRESSION_MAX + 1)),
            "transformer.jsonataConfiguration.expression",
            at_most(EXPRESSION_MAX),
            true,
        ),
        (
            // The same shape, far longer than any renderer quotes whole: the elision a
            // message renderer would otherwise carry is part of what must not appear.
            "a universal target's input past its maximum",
            Member::UniversalInput("u".repeat(UNIVERSAL_INPUT_MAX + 1)),
            "invokeConfiguration.universalTargetParameters.input",
            at_most(UNIVERSAL_INPUT_MAX),
            true,
        ),
        (
            // The trait is on the member itself, reported inside a LIST element.
            "a filter pattern past its maximum",
            Member::FilterPattern(event_pattern(FILTER_PATTERN_MAX + 1)),
            "filterConfiguration.filters.1.member.pattern",
            at_most(FILTER_PATTERN_MAX),
            true,
        ),
        (
            // A member the issue did not cite, under another `@sensitive` structure.
            "an SQS message group past its maximum",
            Member::MessageGroupId("g".repeat(MESSAGE_GROUP_ID_MAX + 1)),
            "invokeConfiguration.sqsParameters.messageGroupId",
            at_most(MESSAGE_GROUP_ID_MAX),
            true,
        ),
        (
            // The control side: the model marks nothing on these, so their clauses keep
            // the value half a caller reads to find what to fix.
            "a subscriber name past its maximum",
            Member::Name("L".repeat(SUBSCRIBER_NAME_MAX + 1)),
            "name",
            at_most(SUBSCRIBER_NAME_MAX),
            false,
        ),
        (
            "a description past its maximum",
            Member::Description("d".repeat(DESCRIPTION_MAX + 1)),
            "description",
            at_most(DESCRIPTION_MAX),
            false,
        ),
    ];

    for (case, member, path, requirement, withheld) in rows {
        let submitted = submitted_value(&member);
        let expected = constraint_envelope(&[if withheld {
            withheld_clause(path, &requirement)
        } else {
            clause(&submitted, path, &requirement)
        }]);

        for operation in ["CreateSubscriber", "UpdateSubscriber"] {
            let body = match (operation, &member) {
                // `UpdateSubscriberRequest` declares no `Name`, so that row has one
                // operation.
                ("UpdateSubscriber", Member::Name(_)) => continue,
                ("UpdateSubscriber", _) => update_body(&member),
                _ => create_body(&member),
            };
            let (status, answered) = wire.send(operation, body).await;
            assert_eq!(
                status,
                INVALID_INPUT_STATUS,
                "case {case:?} on {operation}: expected {INVALID_INPUT_STATUS}, got {status} \
                 with {:?}",
                rendered(&answered)
            );
            let (code, message) = refusal(case, &answered);
            assert_eq!(
                code, INVALID_INPUT_EXCEPTION,
                "case {case:?} on {operation}: expected the modelled error shape, got {code:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
            );
            if withheld {
                // Not one byte of the withheld value, by any rendering: the whole value,
                // a prefix of it, and the byte count an elision marker would name.
                let body_text = rendered(&answered);
                for (what, leak) in [
                    ("the whole value", submitted.clone()),
                    ("a prefix of the value", submitted.chars().take(32).collect()),
                    ("a byte count of the value", format!("{} bytes", submitted.len())),
                ] {
                    assert!(
                        !body_text.contains(&leak),
                        "case {case:?} on {operation}: the response must not disclose {what} of a \
                         sensitive member, got {body_text:?}"
                    );
                }
            }
        }
    }
}

/// The value one row submits, as a clause would quote it.
fn submitted_value(member: &Member) -> String {
    match member {
        Member::Expression(value)
        | Member::UniversalInput(value)
        | Member::FilterPattern(value)
        | Member::MessageGroupId(value)
        | Member::Name(value)
        | Member::Description(value) => value.clone(),
    }
}
