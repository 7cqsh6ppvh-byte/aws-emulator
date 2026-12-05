// SPDX-License-Identifier: CC0-1.0

//! The FORM of the payload a schedule hands its target: when `Target$Input` has to be a
//! JSON DOCUMENT rather than any text at all.
//!
//! `Target$Input` is "the text, or well-formed JSON, passed to the target"
//! (`smithy_query(query="doc", shape="com.amazonaws.scheduler#Target", member="Input")`), and
//! which of the two a schedule may state is decided by the TARGET: an occurrence hands the
//! payload to the one API the target's kind is invoked by ([`super::invocation`]), under the
//! member that API carries a payload in, and some of those members take a JSON document while
//! others take free text or bytes. Where the member is a document — AWS Lambda `Invoke`'s
//! `Payload` ("the JSON that you want to provide to your Lambda function as input"), Step
//! Functions `StartExecution`'s `Input` ("the string that contains the JSON input data"),
//! Amazon EventBridge `PutEvents`'s `Detail` ("a valid JSON object") and the `overrides`
//! document an Amazon ECS `RunTask` is overridden by ([`super::ecs_run_task`]) — text that is
//! not a JSON document could not be handed over at all, so EventBridge Scheduler reads the
//! payload as a document when the schedule is WRITTEN and refuses the write rather than
//! storing a schedule whose every occurrence carries a payload its target cannot take. Where
//! the member takes TEXT or BYTES — an Amazon SQS `SendMessage`'s `MessageBody`, an Amazon SNS
//! `Publish`'s `Message`, an Amazon Kinesis `PutRecord`'s `Data` — any text is a payload the
//! target takes, and nothing about its form is claimed here.
//!
//! Two target kinds are outside this rule for reasons of their own: a SageMaker PIPELINE
//! target is handed no payload at all ([`super::sagemaker_pipeline`]), so its `Input` reaches
//! no member to be a document of; and a UNIVERSAL target's `Input` IS the request of the
//! operation its ARN names, which has its own resolution and its own refusals
//! ([`super::universal_target`]).
//!
//! One concern, shared by the two operations that WRITE a schedule (`CreateSchedule` and
//! `UpdateSchedule`): both carry the member, so an update cannot move a stored schedule onto a
//! payload a create would have refused.
//!
//! The refusal is the 400 `ValidationException` every broken bound of this surface takes. Its
//! sentence is the service's statement that the payload stated for the target is a JSON syntax
//! error, followed by the parser's own location clause — the position in the submitted text at
//! which the reading stopped, which is what tells a caller WHERE its payload stopped being a
//! document. The document itself is NOT echoed into the clause: the source is reported as
//! redacted, as every service of this family reports it
//! ([`::service_common::json_parse_fault`], which is the one reading of where a submitted JSON
//! document stopped parsing).

use ::service_common::json_parse_fault::{location_clause, stopped_at, REDACTED_SOURCE};

/// How this service states a payload that is no JSON document: that the text stated for the
/// target is a JSON syntax error, and where the reading of it stopped. Fixed text but for the
/// position, which is the submitted payload's own.
fn json_syntax_error_in_input(line: usize, column: usize) -> String {
    format!(
        "JSON syntax error in input for the target: {}",
        location_clause(REDACTED_SOURCE, line, column)
    )
}

/// Refuse a `Target$Input` that has to be a JSON document and is not; `None` for a payload
/// that parses, for a target whose API takes the payload as text or bytes, and for a target
/// carrying no payload at all — "if you do not specify anything for this field, EventBridge
/// Scheduler delivers a default notification to the target" (`Target$Input`).
///
/// `target_arn` is `Target$Arn` as the write states it: which API the payload is handed to is
/// what decides whether it has to be a document (see the module docs), and a value that is no
/// ARN names no target at all — its own refusal is the ARN's form
/// ([`super::target_arn::target_arn_violation`]), so nothing is claimed about its payload here.
pub fn target_input_document_violation(target_arn: &str, input: Option<&str>) -> Option<String> {
    let input = input.filter(|input| !input.is_empty())?;
    let parsed = ::service_common::arn::parse(target_arn)?;
    if !handed_over_as_a_json_document(&parsed) {
        return None;
    }
    // A payload past the SIZE this service takes is refused by the bound on that size
    // ([`super::MAX_TARGET_INPUT_BYTES`]), which is the sentence such a write earns, so one is
    // not read as a document here. Both operations charge that bound ahead of this rule, so
    // this stands for a caller that does not: the ordering of the two sentences is stated here
    // rather than left to each caller's chain.
    if input.len() > super::MAX_TARGET_INPUT_BYTES {
        return None;
    }
    let error = ::serde_json::from_str::<::serde_json::Value>(input).err()?;
    let (line, column) = stopped_at(input, &error);
    Some(json_syntax_error_in_input(line, column))
}

/// Whether an occurrence of a target this ARN names hands the payload over as a JSON
/// DOCUMENT, which is the question the kinds are told apart by (see the module docs).
///
/// The kind is read exactly as the invocation itself reads it
/// ([`super::invocation`]): the ARN's vendor for a service that invokes one kind of
/// resource, and the vendor together with the resource type where it invokes several — so a
/// target this emulator hands no payload to is not held to a rule about one.
fn handed_over_as_a_json_document(parsed: &::service_common::arn::Arn<'_>) -> bool {
    // A universal target's `Input` is the named operation's own request, resolved and refused
    // where that call is read.
    if super::universal_target::names_universal_target(parsed) {
        return false;
    }
    match parsed.vendor {
        super::invocation::LAMBDA_ARN_NAMESPACE | super::invocation::STATES_ARN_NAMESPACE => true,
        super::event_bridge_target::EVENTS_ARN_NAMESPACE => {
            super::event_bridge_target::names_event_bus(parsed)
        }
        super::ecs_run_task::ECS_ARN_NAMESPACE => super::ecs_run_task::names_cluster(parsed),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    //! The form this module owns, over a SET of payloads and a SET of target kinds rather than
    //! one recorded pair. The same rule is driven through real requests, on both operations
    //! that write a schedule, in `tests/all/target_input_document.rs`.

    use super::*;

    /// A target whose API takes the payload as a JSON document takes every document and no
    /// other text; one whose API takes text or bytes takes anything.
    #[test]
    fn only_a_target_handed_a_document_is_held_to_one() {
        // (case, the target ARN, whether its payload has to be a document)
        let targets: [(&str, &str, bool); 9] = [
            (
                "a function, invoked with the payload as Invoke's JSON Payload",
                "arn:aws:lambda:eu-west-2:000000000000:function:fn",
                true,
            ),
            (
                "a state machine, started with the payload as its JSON Input",
                "arn:aws:states:eu-west-2:000000000000:stateMachine:sm",
                true,
            ),
            (
                "an event bus, published to with the payload as the entry's Detail",
                "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                true,
            ),
            (
                "a cluster, whose run is overridden by the payload",
                "arn:aws:ecs:eu-west-2:000000000000:cluster/batch",
                true,
            ),
            (
                "a queue, sent the payload as a message body",
                "arn:aws:sqs:eu-west-2:000000000000:q",
                false,
            ),
            (
                "a topic, published the payload as a message",
                "arn:aws:sns:eu-west-2:000000000000:topic",
                false,
            ),
            (
                "a stream, written the payload as a record's data",
                "arn:aws:kinesis:eu-west-2:000000000000:stream/s",
                false,
            ),
            (
                // Handed no payload at all, so nothing is claimed about its form.
                "a pipeline, whose run carries the schedule's parameters instead",
                "arn:aws:sagemaker:eu-west-2:000000000000:pipeline/p",
                false,
            ),
            (
                // Its own request, resolved and refused where that call is read.
                "a universal target, whose Input is the named operation's request",
                "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
                false,
            ),
        ];
        // One payload: the case, the text, and the position the reading of it stops at —
        // `None` for a payload that IS a document.
        type Payload = (&'static str, &'static str, Option<(usize, usize)>);
        let payloads: [Payload; 8] = [
            ("an object", "{\"a\":1}", None),
            ("a top-level array", "[1,\"two\"]", None),
            ("a JSON string", "\"text as a document\"", None),
            ("a number", "7", None),
            ("the empty object", "{}", None),
            ("text that is no document at all", "some plain text", Some((1, 1))),
            ("an object that was never closed", "{\"a\":1", Some((1, 7))),
            (
                "a document whose second line states no value",
                "{\n  \"a\": oops\n}",
                Some((2, 8)),
            ),
        ];

        for (target_case, target_arn, must_be_a_document) in targets {
            for (payload_case, payload, stops_at) in payloads {
                let case = format!("{target_case} handed {payload_case}");
                let refusal = target_input_document_violation(target_arn, Some(payload));
                let expected = match (must_be_a_document, stops_at) {
                    (true, Some((line, column))) => Some(json_syntax_error_in_input(line, column)),
                    _ => None,
                };
                assert_eq!(
                    refusal, expected,
                    "case {case:?}: expected {expected:?} for {payload:?}, got {refusal:?}"
                );
            }
            // A target carrying no payload states no document, whatever its kind.
            let refusal = target_input_document_violation(target_arn, None);
            assert!(
                refusal.is_none(),
                "case {target_case:?}: expected no refusal for a target carrying no payload, got \
                 {refusal:?}"
            );
        }
    }

    /// A value that is no ARN names no target, so its payload is not read as a document: what
    /// such a write earns is the ARN's own refusal.
    #[test]
    fn a_target_that_is_no_arn_is_not_held_to_a_payload_form() {
        for value in ["not-an-arn", "", "arn:aws:lambda:eu-west-2:000000000000"] {
            let refusal = target_input_document_violation(value, Some("some plain text"));
            assert!(
                refusal.is_none(),
                "case {value:?}: expected no payload refusal for a value that is no ARN, got \
                 {refusal:?}"
            );
        }
    }
}
