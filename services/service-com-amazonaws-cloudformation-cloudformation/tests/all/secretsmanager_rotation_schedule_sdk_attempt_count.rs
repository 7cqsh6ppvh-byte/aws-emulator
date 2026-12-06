// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::SecretsManager::RotationSchedule` reports when the service that owns the
//! rotation refused the call its provider made, end to end over the awsQuery wire.
//!
//! RULE under test: **the SHAPE of the SDK diagnostic quoted in a failed resource's
//! `ResourceStatusReason` belongs to the PROVIDER that made the refused call — the SDK client
//! that provider was built against — and not to the service it called: the rotation schedule's
//! provider closes the diagnostic with the number of attempts its SDK made, so every refusal it
//! reports reads `<the service's sentence> (Service: SecretsManager, Status Code: <status>,
//! Request ID: <the id of that call>) (SDK Attempt Count: <attempts>)` inside the handler
//! envelope, whichever refusal of that service it ran into.**
//!
//! Why it matters: deploy-time tooling (and a human reading a rollback) parses the handler
//! reason to recover which service refused, with what HTTP status and under which request id,
//! so it can correlate the failure with that service's own records. A reason that stops at the
//! envelope for one provider of a service and counts its attempts for another is only
//! parseable if the clause is read as the provider writes it — which is what this pins, against
//! the sibling suites that hold the SECRET's and the resource POLICY's providers of the same
//! service to the bare envelope their own recorded reasons carry
//! ([`crate::secretsmanager_refusal_sdk_diagnostic`],
//! [`crate::secretsmanager_type_refusal_diagnostics`]).
//!
//! The rows differ along what the rule generalises over: WHICH refusal of the owning service
//! this one provider ran into, and so which sentence, which error code and which
//! `HandlerErrorCode` class travel in the reason — a secret that service does not hold, a
//! secret that has no rotation function, a declared rotation function that is no function ARN
//! at all, and a function whose own policy does not let that service invoke it (the recorded
//! case). The sentences are the owning service's own, read from the crate that owns them.

use serde_json::{json, Value};

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use service_com_amazonaws_secretsmanager_secretsmanager::state::{
    rotation, NO_ROTATION_FUNCTION_MESSAGE, SECRET_NOT_FOUND_MESSAGE,
};

use crate::refused_resource_sdk_exception::parts;
use crate::secretsmanager_refusal_sdk_diagnostic::{assert_diagnostic, seed_a_secret};
use crate::stack_lifecycle::{
    create_stack, resource_event_reason, router, settled_stack, xml_text, ACCOUNT_ID, REGION,
};
use crate::stack_owned_secret_teardown::secretsmanager;

/// The logical id every row declares its schedule under, so the resource the stack fails is
/// unambiguous.
const SCHEDULE: &str = "SecretRotation";

/// The attempt count this provider's SDK reports for every refusal below: each is a condition
/// that cannot clear on its own — a malformed declaration, a resource that is not there, a
/// permission that was not granted — so the call that raised it was the one call the SDK was
/// asked for.
const SINGLE_ATTEMPT: u32 = 1;

/// The HTTP status AWS Secrets Manager answers each of these refusals with: it speaks awsJson1_1,
/// whose envelope discriminates a failure by the error type in the body, so every client error of
/// it travels with the ordinary bad-request status.
const REFUSAL_STATUS: u16 = 400;

/// The `HandlerErrorCode` class a refusal of the REQUEST the declaration asked for falls in.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The class a refusal that names a resource the owning service does not hold falls in.
const NOT_FOUND: &str = "NotFound";

/// The class a refusal for want of a permission falls in.
const ACCESS_DENIED: &str = "AccessDenied";

/// Which refusal of the owning service a row's declaration runs into — the dimension the rule
/// generalises over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// The secret the schedule names is not one that service holds.
    SecretIsNotThere,
    /// The secret is there, and neither it nor the declaration names a rotation function.
    NoRotationFunction,
    /// The declared `RotationLambdaARN` is not the ARN of a Lambda function.
    NotAFunctionArn,
    /// The declared `RotationLambdaARN` names a function whose own policy does not let that
    /// service invoke it — the recorded case, reached here through a function AWS Lambda holds
    /// no policy for at all.
    InvocationNotPermitted,
}

/// One row: the declaration, the refusal it runs into and the class that refusal is filed under.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    /// The stack the row deploys, which also names the secret it seeds or addresses so no two
    /// rows collide.
    stack: &'static str,
    refused: Refused,
    expected_class: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a rotation declared on a secret the service does not hold",
        stack: "smrotationattemptsabsentsecret",
        refused: Refused::SecretIsNotThere,
        expected_class: NOT_FOUND,
    },
    Row {
        case: "a rotation declared on a secret that has no rotation function",
        stack: "smrotationattemptsnofunction",
        refused: Refused::NoRotationFunction,
        expected_class: INVALID_REQUEST,
    },
    Row {
        case: "a rotation function that is no function ARN at all",
        stack: "smrotationattemptsbadarn",
        refused: Refused::NotAFunctionArn,
        expected_class: INVALID_REQUEST,
    },
    Row {
        // The recorded case: the invocation the rotation needs is not admitted, which a
        // function nothing granted anything on is one way of being.
        case: "a rotation function whose policy admits no invocation",
        stack: "smrotationattemptsnogrant",
        refused: Refused::InvocationNotPermitted,
        expected_class: ACCESS_DENIED,
    },
];

/// Whether the row SEEDS the secret its declaration addresses through the owning service's own
/// wire: every row but the one about a secret that service does not hold.
fn seeds_the_secret(row: &Row) -> bool {
    row.refused != Refused::SecretIsNotThere
}

/// A well-formed Lambda function ARN naming a function nothing created, for the row whose
/// rotation function AWS Lambda holds no policy for.
fn absent_function_arn(row: &Row) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT_ID}:function:{}-rotator", row.stack)
}

/// The `RotationLambdaARN` a row declares, or `None` for a row that declares none.
fn rotation_lambda_arn(row: &Row) -> Option<String> {
    match row.refused {
        Refused::SecretIsNotThere | Refused::NoRotationFunction => None,
        // A value of the modelled length that is not a function's ARN: the `RotationLambdaARN`
        // member states no pattern, so what names a function is the owning service's judgement.
        Refused::NotAFunctionArn => Some("not-an-arn".to_string()),
        Refused::InvocationNotPermitted => Some(absent_function_arn(row)),
    }
}

/// The sentence the owning service words for a row's refusal — that service's own wording, read
/// from the crate that owns it rather than copied here, which is also what says WHICH refusal of
/// the called operation the row reached.
fn sentence(row: &Row) -> String {
    match row.refused {
        Refused::SecretIsNotThere => SECRET_NOT_FOUND_MESSAGE.to_string(),
        Refused::NoRotationFunction => NO_ROTATION_FUNCTION_MESSAGE.to_string(),
        Refused::NotAFunctionArn => rotation::not_a_function_message(REGION),
        Refused::InvocationNotPermitted => rotation::invoke_not_permitted_message(),
    }
}

/// A template declaring ONE rotation schedule over the row's secret.
fn template(row: &Row) -> String {
    let mut properties = serde_json::Map::new();
    properties.insert("SecretId".to_string(), Value::String(row.stack.to_string()));
    if let Some(arn) = rotation_lambda_arn(row) {
        properties.insert("RotationLambdaARN".to_string(), Value::String(arn));
    }
    json!({
        "Resources": {
            SCHEDULE: {
                "Type": "AWS::SecretsManager::RotationSchedule",
                "Properties": Value::Object(properties),
            }
        }
    })
    .to_string()
}

#[tokio::test]
async fn a_refused_rotation_schedule_reports_its_sdk_attempt_count() {
    for row in ROWS {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration, not what
        // another row left behind.
        let router = router();
        if seeds_the_secret(row) {
            seed_a_secret(&router, case, row.stack).await;
        }

        let (status_code, body) = create_stack(&router, row.stack, &template(row), &[]).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
        );
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused call to roll the stack back, got {described}"
        );

        let reason =
            resource_event_reason(&router, row.stack, SCHEDULE, resource_status::CREATE_FAILED)
                .await;
        let (quoted, class) = parts(case, &reason);
        assert_diagnostic(
            case,
            &quoted,
            &sentence(row),
            REFUSAL_STATUS,
            Some(SINGLE_ATTEMPT),
        );
        assert_eq!(
            class, row.expected_class,
            "case {case:?}: expected the {} class, got {class:?} in {reason:?}",
            row.expected_class
        );

        // The refusal was the owning service's own, so a seeded secret is still there and
        // carries no rotation at all: nothing was configured under the reason reported above.
        if seeds_the_secret(row) {
            let (described_code, described_secret) =
                secretsmanager(&router, "DescribeSecret", &json!({"SecretId": row.stack})).await;
            assert_eq!(
                described_code, 200,
                "case {case:?}: expected DescribeSecret({}) to answer 200, got \
                 {described_code} {described_secret}",
                row.stack
            );
            assert_eq!(
                described_secret["RotationEnabled"].as_bool(),
                None,
                "case {case:?}: expected the refused schedule to leave the secret with no \
                 rotation, got {described_secret}"
            );
        }
    }
}
