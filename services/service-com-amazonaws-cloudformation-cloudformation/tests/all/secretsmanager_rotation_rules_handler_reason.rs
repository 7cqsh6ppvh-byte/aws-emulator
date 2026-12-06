// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::SecretsManager::RotationSchedule` reports when AWS Secrets Manager refused
//! the rotation it declared, end to end over the awsQuery wire.
//!
//! RULE under test: **a resource provider reports a refused call as the exception its OWN SDK
//! raised, and the shape of the diagnostic that exception carries belongs to the provider
//! rather than to the service it called: the rotation schedule's provider words the
//! comma-separated envelope — the service as its SDK names it, the HTTP status that service
//! answered and the id of the call — FOLLOWED by how many attempts its SDK made at the call,
//! all of it quoted inside the handler envelope and closed by the `RequestToken` of the
//! resource request and the `HandlerErrorCode` class the refusal falls in.**
//!
//! Why it matters: a deployment pipeline parses a `CREATE_FAILED`/`UPDATE_FAILED` reason to
//! recover WHICH service refused the resource and with what HTTP status, and reports the
//! call's id and how often it was attempted to whoever has to act on it. A reason carrying
//! only a sentence leaves nothing to parse, and one that drops the attempt count for this
//! type while carrying it for another makes the clause unparseable.
//!
//! The rows differ along what the rule generalises over: the rotation rules the declaration
//! states — each published bound of the rotation frequency beside each form a schedule
//! expression takes — so the reported envelope cannot depend on either value. The boundary of
//! the rule is the last test: rules stating ONE schedule are not refused for the rules at all,
//! and the reason the resource then reports carries the owning service's other sentence in the
//! same envelope.
//!
//! The sentences are the owning service's own constants, read from the crate that owns them
//! rather than copied here.

use serde_json::{json, Value};

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use service_com_amazonaws_secretsmanager_secretsmanager::state::{
    CONFLICTING_ROTATION_SCHEDULE_MESSAGE, NO_ROTATION_FUNCTION_MESSAGE,
};

use crate::refused_resource_sdk_exception::parts;
use crate::secretsmanager_refusal_sdk_diagnostic::{assert_diagnostic, seed_a_secret};
use crate::stack_lifecycle::{
    create_stack, resource_event_reason, router, settled_stack, xml_text,
};

/// The logical id every row declares its rotation under, so the resource the stack fails is
/// unambiguous.
const DECLARED: &str = "RotationSchedule";

/// The `HandlerErrorCode` class a refusal of the REQUEST the declaration asked for falls in,
/// which is what every validation refusal of an owning service is.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The HTTP status AWS Secrets Manager answers a refused parameter with, which is the status
/// the SDK diagnostic states.
const REFUSED_STATUS: u16 = 400;

/// How many attempts the provider's SDK reports for a refusal it does not retry: a refusal of
/// the request cannot clear on its own, so the call that raised it was the one call the
/// provider asked for.
const SINGLE_ATTEMPT: u32 = 1;

/// The rotation function the declarations name, so the rules are what the call is refused for
/// rather than a function the declaration left out.
const ROTATION_FUNCTION: &str =
    "arn:aws:lambda:us-west-2:000000000000:function:rotate-a-stack-secret";

/// One row: the rules the declaration states, and the stack it deploys them in.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    /// The stack the row deploys, which also names the secret it seeds so no two rows
    /// collide.
    stack: &'static str,
    /// The rotation frequency the rules state, in days.
    days: i64,
    /// The schedule expression the rules state beside it.
    expression: &'static str,
}

/// The rows span both members' value classes: the published bounds of the rotation frequency
/// (`AutomaticallyRotateAfterDaysType`, `@range` 1..1000, the Secrets Manager Smithy model)
/// and the two forms a schedule expression takes ("a rate() or cron() expression",
/// `RotationRulesType$ScheduleExpression`), with the rate in each unit it expresses an
/// interval in.
const ROWS: &[Row] = &[
    Row {
        // The recorded case: a frequency between the bounds beside a rate in days.
        case: "a mid-range frequency beside a rate in days",
        stack: "sm-rotation-rules-rate-days",
        days: 30,
        expression: "rate(10 days)",
    },
    Row {
        case: "the shortest frequency beside a rate in hours",
        stack: "sm-rotation-rules-rate-hours",
        days: 1,
        expression: "rate(12 hours)",
    },
    Row {
        case: "the longest frequency beside a cron calendar",
        stack: "sm-rotation-rules-cron",
        days: 1000,
        expression: "cron(0 8 1 * ? *)",
    },
];

/// A template declaring ONE rotation schedule over `secret`, with the `RotationRules` the
/// caller passes.
fn template(secret: &str, rules: Value) -> String {
    json!({
        "Resources": {
            DECLARED: {
                "Type": "AWS::SecretsManager::RotationSchedule",
                "Properties": {
                    "SecretId": secret,
                    "RotationLambdaARN": ROTATION_FUNCTION,
                    "RotationRules": rules,
                    "RotateImmediatelyOnUpdate": false,
                },
            }
        }
    })
    .to_string()
}

/// Deploy one row's template over a seeded secret and answer the reason the stack recorded
/// against the rotation it refused.
async fn refused_reason(case: &str, stack: &str, rules: Value) -> String {
    // A router of its own per case: what each one is about is its own declaration, not what
    // another left behind.
    let router = router();
    seed_a_secret(&router, case, stack).await;
    let (status_code, body) = create_stack(&router, stack, &template(stack, rules), &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
    );
    let described = settled_stack(&router, case, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::ROLLBACK_COMPLETE),
        "case {case:?}: expected the refused rotation to roll the stack back, got {described}"
    );
    resource_event_reason(&router, stack, DECLARED, resource_status::CREATE_FAILED).await
}

#[tokio::test]
async fn conflicting_rotation_rules_are_reported_as_the_providers_sdk_exception() {
    for row in ROWS {
        let case = row.case;
        let reason = refused_reason(
            case,
            row.stack,
            json!({
                "AutomaticallyAfterDays": row.days,
                "ScheduleExpression": row.expression,
            }),
        )
        .await;
        let (quoted, class) = parts(case, &reason);
        assert_diagnostic(
            case,
            &quoted,
            CONFLICTING_ROTATION_SCHEDULE_MESSAGE,
            REFUSED_STATUS,
            Some(SINGLE_ATTEMPT),
        );
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class for rules stating two \
             schedules, got {class:?} in {reason:?}"
        );
    }
}

/// The boundary of the rule: rules stating ONE schedule get past the rules entirely, so the
/// reason the resource reports carries the owning service's OTHER sentence — in the same
/// envelope, which is the provider's and not the refusal's.
#[tokio::test]
async fn one_rotation_schedule_is_not_refused_for_the_rules() {
    let case = "a rotation frequency alone, on a secret with no rotation function";
    let stack = "sm-rotation-rules-one-schedule";
    // The declaration names no rotation function, so what the call is refused for is the
    // secret having none — the refusal that follows the rules being accepted.
    let router = router();
    seed_a_secret(&router, case, stack).await;
    let declared = json!({
        "Resources": {
            DECLARED: {
                "Type": "AWS::SecretsManager::RotationSchedule",
                "Properties": {
                    "SecretId": stack,
                    "RotationRules": {"AutomaticallyAfterDays": 30},
                },
            }
        }
    })
    .to_string();
    let (status_code, body) = create_stack(&router, stack, &declared, &[]).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
    );
    let described = settled_stack(&router, case, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::ROLLBACK_COMPLETE),
        "case {case:?}: expected the refused rotation to roll the stack back, got {described}"
    );
    let reason =
        resource_event_reason(&router, stack, DECLARED, resource_status::CREATE_FAILED).await;
    let (quoted, class) = parts(case, &reason);
    assert!(
        !quoted.contains(CONFLICTING_ROTATION_SCHEDULE_MESSAGE),
        "case {case:?}: expected one schedule not to be refused for the rules, got {quoted:?}"
    );
    assert_diagnostic(
        case,
        &quoted,
        NO_ROTATION_FUNCTION_MESSAGE,
        REFUSED_STATUS,
        Some(SINGLE_ATTEMPT),
    );
    assert_eq!(
        class, INVALID_REQUEST,
        "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
    );
}
