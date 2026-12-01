// SPDX-License-Identifier: CC0-1.0

//! The RULE-ID segment of a caller-supplied resource ARN is part of the form the
//! authorization gate judges.
//!
//! The rule under test: the gate that decides whether a caller-supplied resource
//! string names a resource of this service judges that string against the WHOLE
//! modelled ARN form — every segment and the character class of each — so a
//! string that departs from that form anywhere, including inside its last
//! segment, is answered `AccessDeniedException` (403) before the modelled walk
//! runs, and never `InvalidParameterValueException` (400). The form is the
//! model's `RuleArn`
//! (`^arn:aws:compute-optimizer::[0-9]{12}:automation-rule/[a-zA-Z0-9_-]+$`,
//! from `smithy_query(query="shape",shape="RuleArn")`); the sibling suites cover
//! the segments BEFORE the rule id ([`crate::unauthorized_resource_message`]) and
//! the ORDER the three refusals are chosen in
//! ([`crate::resource_arn_refusal_order`]).
//!
//! Every row of the tables below keeps every other segment of the ARN exactly as
//! the pattern spells it, so the rule-id segment is the only thing that decides
//! the answer. The rows vary what the rule generalises over: the OPERATION
//! judging (every one of this service whose input names a resource by ARN) and
//! the CHARACTER that puts the rule id outside the class — or, for the second
//! table, each character kind the class admits, and the shortest and a long id
//! built from them, since the class is quantified `+` and the model bounds its
//! length no further.
//!
//! Every case drives the service through the awsJson1_0 router a real caller
//! reaches, using [`crate::automation_rule_lifecycle`]'s harness.

use crate::automation_rule_lifecycle::{assert_refused, call, emulator};
use crate::error_payloads::error_message;
use crate::resource_arn_refusal_order::request_with_another_member_invalid;
use crate::unauthorized_resource_message::{expected_message, request_for, RESOURCE_OPERATIONS};
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_state;

/// A resource string whose every segment but the rule id is exactly the form the
/// model's `RuleArn` spells — the partition, this service's ARN namespace, the
/// EMPTY region segment, the 12-digit account and the `automation-rule/`
/// resource type — so what it names depends on `rule_id` alone.
fn rule_arn_with_id(rule_id: &str) -> String {
    format!(
        "arn:aws:compute-optimizer::{}:automation-rule/{rule_id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// Rule-id segments OUTSIDE the class the model admits after `automation-rule/`
/// (`[a-zA-Z0-9_-]+`, from
/// `smithy_query(query="shape",shape="RuleArn")`): one row per kind of character
/// the class leaves out, plus the empty segment the `+` quantifier excludes.
fn rule_ids_outside_the_class() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a space", "bad id"),
        ("a colon", "a:b"),
        ("a slash", "a/b"),
        ("a dot", "rule.1"),
        ("a plus", "a+b"),
        ("a percent", "a%b"),
        ("an asterisk", "*"),
        ("an at sign", "rule@account"),
        ("a hash", "rule#1"),
        ("a tab", "rule\tid"),
        ("a newline", "rule\nid"),
        ("a non-ascii letter", "règle"),
        ("a non-ascii digit", "rule\u{0661}"),
        ("nothing at all", ""),
    ]
}

/// Rule-id segments INSIDE that class: one row per character kind it admits, the
/// shortest id the `+` allows, and a long one, so the gate is shown to admit the
/// whole class rather than only the 16-character ids a create of this service
/// mints.
fn rule_ids_inside_the_class() -> Vec<(&'static str, String)> {
    vec![
        ("one lowercase letter", "a".to_string()),
        ("one uppercase letter", "A".to_string()),
        ("one digit", "0".to_string()),
        ("one underscore", "_".to_string()),
        ("one hyphen", "-".to_string()),
        ("the minted shape", "42d39f82e52fa35c".to_string()),
        ("every admitted kind", "Rule_9-id".to_string()),
        ("a long id", "r".repeat(200)),
    ]
}

/// A rule id outside the modelled class makes the whole string name no rule of
/// this service, so every operation that takes a resource ARN answers the
/// authorization refusal — with the IAM denial built from that request, and never
/// the 400 the modelled `@pattern` walk would answer with.
#[tokio::test]
async fn a_rule_id_outside_the_modelled_class_is_an_authorization_refusal() {
    let router = emulator();
    // The key the harness presents names no session, so it speaks for the
    // identity this emulator publishes.
    let principal = sts_state::ambient_identity().arn;

    for operation in RESOURCE_OPERATIONS {
        for (kind, rule_id) in rule_ids_outside_the_class() {
            let resource = rule_arn_with_id(rule_id);
            let case = format!("{operation} on a rule id with {kind}");
            let answer = call(&router, operation, &request_for(operation, &resource)).await;
            assert_refused(answer.clone(), 403, "AccessDeniedException", &case);
            let stated = error_message(&answer.1);
            assert_eq!(
                stated,
                expected_message(&principal, operation, &resource),
                "case {case:?}: expected the IAM denial built from the request, got {stated:?}"
            );
        }
    }
}

/// The classification the gate exists to prevent: a rule id outside the class is
/// the 403 even when another member of the SAME request really is outside its own
/// modelled constraint, so a string that names no rule of this service is never
/// reported as a bad parameter.
#[tokio::test]
async fn a_rule_id_outside_the_class_is_judged_before_any_other_member() {
    let router = emulator();

    for operation in RESOURCE_OPERATIONS {
        for (kind, rule_id) in rule_ids_outside_the_class() {
            let resource = rule_arn_with_id(rule_id);
            let Some((broken, request)) =
                request_with_another_member_invalid(operation, &resource, 1)
            else {
                // The two readers model no member but the resource ARN, so there
                // is nothing else to break; their ordering is the case above.
                continue;
            };
            let case = format!(
                "{operation} on a rule id with {kind}: {broken} also outside its constraint"
            );
            assert_refused(
                call(&router, operation, &request).await,
                403,
                "AccessDeniedException",
                &case,
            );
        }
    }
}

/// The boundary: a rule id INSIDE the class names a rule of this service, so the
/// string passes the gate and is answered by the lookup that finds no such rule —
/// 404, not 403 — for every operation that takes a resource ARN.
#[tokio::test]
async fn a_rule_id_inside_the_modelled_class_reaches_the_lookup() {
    let router = emulator();

    for operation in RESOURCE_OPERATIONS {
        for (kind, rule_id) in rule_ids_inside_the_class() {
            let resource = rule_arn_with_id(&rule_id);
            let case = format!("{operation} on a rule id that is {kind}");
            let answer = call(&router, operation, &request_for(operation, &resource)).await;
            assert_refused(answer.clone(), 404, "ResourceNotFoundException", &case);
            let stated = error_message(&answer.1);
            assert!(
                !stated.contains("is not authorized to perform"),
                "case {case:?}: expected the operation's own not-found, got {stated:?}"
            );
        }
    }
}
