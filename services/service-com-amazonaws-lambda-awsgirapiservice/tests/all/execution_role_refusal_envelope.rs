// SPDX-License-Identifier: CC0-1.0

//! The WIRE ENVELOPE a write naming an execution role this service cannot assume is refused
//! with.
//!
//! RULE: an operation that STORES the execution role a function runs as resolves that role
//! against this account's IAM BEFORE it persists anything, and every answer saying this
//! service cannot assume it — a name the account holds no role under, as much as a role it
//! holds whose trust policy does not let `lambda.amazonaws.com` perform `sts:AssumeRole` —
//! refuses the write whole: HTTP 400 with the modelled `InvalidParameterValueException`
//! (`errorKind` client, `httpError` 400, members `Type` and `message`:
//! `smithy_query(query="shape", shape="InvalidParameterValueException")`), the shape named in
//! the `x-amzn-errortype` header the protocol carries an error code in, `Type` naming the
//! class of a caller-caused failure, and `message` carrying Lambda's fixed sentence for this
//! error class — fixed text that names nothing of the request. A value this account's IAM
//! answers NOTHING about, which is a role of another account, is served and stored as
//! supplied.
//!
//! What this suite adds to its siblings: `create_function_precondition_order.rs` pins WHEN the
//! role is screened and WHICH sentence is answered, `execution_role_resolution.rs` pins what
//! happens with no IAM to ask, and `core/router/tests/all/lambda_execution_role_trust.rs` pins
//! WHICH answers IAM gives are refusals. None of them asserts the `Type` member, which is the
//! member of this error class a client tells a caller-caused refusal from a service failure by
//! — so this suite asserts every member of the envelope AWS words, on BOTH write paths, inside
//! the crate that owns the two handlers that answer it.
//!
//! The rows differ along what the rule generalises over: what IAM answers about the role (no
//! role held under the name, a held role trusting another service, a held role naming this
//! service in a `Deny`, a held role granting this service an action that is not assuming the
//! role, a held role whose document grants nothing at all, a held role that does admit this
//! service), and the form of the ARN (at the account root, under a path, over every character
//! class a role name admits, and of another account). Each row is driven on `CreateFunction`
//! and on `UpdateFunctionConfiguration`.
//!
//! IAM is mounted BESIDE Lambda on ONE engine, exactly as `core/router/src/lib.rs` mounts
//! them, and every held role is created through IAM's own `CreateRole`, so what the check
//! reads is the trust document IAM persisted and not a copy this suite made.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capacity_provider_operator_role::{given_role, router_with_iam, trust};
use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, zip_file, Answer, ACCOUNT,
};

/// The service principal a function's execution role has to admit.
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";

/// A principal that is not this service, so a role trusting only it withholds the assume.
const OTHER_PRINCIPAL: &str = "ec2.amazonaws.com";

/// AWS's refusal of an execution role Lambda cannot assume: fixed text for this error class,
/// carrying nothing of the request or of the state.
const NOT_ASSUMABLE: &str = "The role defined for the function cannot be assumed by Lambda.";

/// The modelled error the refusal is answered as, and the status the model pins on it.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const REFUSAL_STATUS: u16 = 400;

/// The header restJson1 carries an error's shape name in.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The error-body member naming whose fault the failure is, and the class AWS words there for a
/// request the caller can fix. Stated as the literal AWS answers rather than taken from the
/// implementation's own constant, so a drift in that constant fails here.
const FAULT_CLASS: &str = "Type";
const USER_FAULT: &str = "User";

/// One row: what IAM answers about the role a write names, the ARN the write carries, and
/// whether that answer lets the write through.
struct Row {
    case: &'static str,
    role_arn: String,
    served: bool,
}

/// A trust policy carrying `statements`, for the forms the sibling [`trust`] helper (one
/// `sts:AssumeRole` statement per principal) does not spell.
fn document(statements: Value) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// The table: one row per answer IAM can give about a caller-supplied execution role. The
/// held rows are created through IAM's own `CreateRole` on the engine Lambda reads.
async fn rows(router: &MultiServiceRouter) -> Vec<Row> {
    let held_withholding = given_role(
        router,
        "a held role trusting another service",
        "refusal-envelope-withholding",
        &trust("Allow", OTHER_PRINCIPAL),
    )
    .await;
    let held_denying = given_role(
        router,
        "a held role denying this service",
        "refusal-envelope-denying",
        &trust("Deny", LAMBDA_PRINCIPAL),
    )
    .await;
    let held_other_action = given_role(
        router,
        "a held role granting this service another action",
        "refusal-envelope-other-action",
        &document(json!([{
            "Effect": "Allow",
            "Principal": { "Service": LAMBDA_PRINCIPAL },
            "Action": "s3:GetObject",
        }])),
    )
    .await;
    let held_granting_nothing = given_role(
        router,
        "a held role whose document grants nothing",
        "refusal-envelope-empty",
        &document(json!([])),
    )
    .await;
    let held_admitting = given_role(
        router,
        "a held role admitting this service",
        "refusal-envelope-admitting",
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;

    vec![
        Row {
            case: "a name this account's IAM holds no role under",
            role_arn: format!("arn:aws:iam::{ACCOUNT}:role/refusal-envelope-never-created"),
            served: false,
        },
        Row {
            case: "an unheld role under a path",
            role_arn: format!(
                "arn:aws:iam::{ACCOUNT}:role/service-role/refusal-envelope-never-created"
            ),
            served: false,
        },
        Row {
            // Every character class the model's `RoleArn` pattern admits in a role name
            // (`smithy_query(query="shape", shape="RoleArn")`).
            case: "an unheld role name holding every admitted character class",
            role_arn: format!("arn:aws:iam::{ACCOUNT}:role/a_b-1+2=3,4.5@6"),
            served: false,
        },
        Row {
            case: "a held role whose trust policy names another service",
            role_arn: held_withholding,
            served: false,
        },
        Row {
            case: "a held role whose trust policy denies this service",
            role_arn: held_denying,
            served: false,
        },
        Row {
            case: "a held role granting this service an action that is not assuming the role",
            role_arn: held_other_action,
            served: false,
        },
        Row {
            case: "a held role whose trust document grants nothing at all",
            role_arn: held_granting_nothing,
            served: false,
        },
        Row {
            case: "a held role whose trust policy admits this service",
            role_arn: held_admitting,
            served: true,
        },
        Row {
            case: "another account's role, which this account's IAM answers nothing about",
            role_arn: "arn:aws:iam::123456789012:role/remote-exec".to_string(),
            served: true,
        },
    ]
}

/// The create request a row makes: a package that resolves, so the ROLE is the only
/// precondition in question.
fn create_body(name: &str, role_arn: &str) -> Value {
    json!({
        "FunctionName": name,
        "Role": role_arn,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": zip_file(&package_bytes(64)) },
    })
}

/// `GetFunctionConfiguration` on `name`.
async fn read_configuration(router: &MultiServiceRouter, name: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &Value::Null,
    )
    .await
}

/// Every member of the refusal AWS words for a role this service cannot assume: the status,
/// the error code the protocol carries in its own header, the class of the fault and the
/// fixed sentence.
fn assert_not_assumable(case: &str, answer: &Answer) {
    let body = String::from_utf8_lossy(&answer.body).to_string();
    assert_eq!(
        answer.status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {} {body}",
        answer.status
    );
    let errortype = answer.header(ERROR_TYPE_HEADER);
    assert_eq!(
        errortype.as_deref(),
        Some(INVALID_PARAMETER),
        "case {case:?}: expected the {ERROR_TYPE_HEADER} header to name \
         {INVALID_PARAMETER:?}, got {errortype:?}: {body}"
    );
    let class = answer.string(FAULT_CLASS);
    assert_eq!(
        class.as_deref(),
        Some(USER_FAULT),
        "case {case:?}: expected the fault class {USER_FAULT:?}, got {class:?}: {body}"
    );
    let message = answer.string("message");
    assert_eq!(
        message.as_deref(),
        Some(NOT_ASSUMABLE),
        "case {case:?}: expected {NOT_ASSUMABLE:?}, got {message:?}"
    );
}

/// RULE (above), on the create path: a role IAM answers this service cannot assume refuses
/// `CreateFunction` with the whole modelled envelope and leaves no function behind, while a
/// role it answers nothing against is stored as supplied.
#[tokio::test]
async fn create_function_refusal_carries_the_whole_modelled_envelope() {
    let (router, _engine) = router_with_iam();

    for (index, row) in rows(&router).await.iter().enumerate() {
        let name = format!("refusal-envelope-create-{index}");
        let answer = create_function(&router, &create_body(&name, &row.role_arn)).await;
        if row.served {
            assert_eq!(
                answer.status,
                201,
                "case {:?}: a role IAM answers nothing against must be created, got {} {}",
                row.case,
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        } else {
            assert_not_assumable(row.case, &answer);
        }

        // The answer and the store agree: a refused create persisted nothing, and a served
        // one runs as the role the request named.
        let read = read_configuration(&router, &name).await;
        let expected_status = if row.served { 200 } else { 404 };
        assert_eq!(
            read.status,
            expected_status,
            "case {:?}: expected HTTP {expected_status} reading the function back, got {} {}",
            row.case,
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        if row.served {
            let stored = read.string("Role");
            assert_eq!(
                stored.as_deref(),
                Some(row.role_arn.as_str()),
                "case {:?}: expected the stored role to be {}, got {stored:?}",
                row.case,
                row.role_arn
            );
        }
    }
}

/// RULE (above), on the other write path: `UpdateFunctionConfiguration` answers the same
/// envelope for the same answers, and a refused update leaves the role the function already
/// ran as in place.
#[tokio::test]
async fn update_function_configuration_refusal_carries_the_whole_modelled_envelope() {
    let (router, engine) = router_with_iam();
    let rows = rows(&router).await;

    // The function starts under a role this account's IAM holds and whose trust policy admits
    // this service, so each row's update is judged on the role it names and nothing else.
    let mut current = given_role(
        &router,
        "the function's first role",
        "refusal-envelope-update-base",
        &trust("Allow", LAMBDA_PRINCIPAL),
    )
    .await;
    let name = "refusal-envelope-update";
    let created = create_function(&router, &create_body(name, &current)).await;
    assert_eq!(
        created.status,
        201,
        "case \"the function's first role\": expected the function to be created, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );

    for row in &rows {
        // "During this time, you can't invoke or modify the function": the clock-owed
        // transitions are brought forward rather than waited out.
        make_update_due(&engine);
        let answer = json_call(
            &router,
            "PUT",
            &format!("/2015-03-31/functions/{name}/configuration"),
            &json!({ "Role": row.role_arn }),
        )
        .await;
        if row.served {
            assert_eq!(
                answer.status,
                200,
                "case {:?}: a role IAM answers nothing against must be stored, got {} {}",
                row.case,
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            current = row.role_arn.clone();
        } else {
            assert_not_assumable(row.case, &answer);
        }

        make_update_due(&engine);
        let read = read_configuration(&router, name).await;
        assert_eq!(
            read.status,
            200,
            "case {:?}: expected the configuration to read back, got {} {}",
            row.case,
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let stored = read.string("Role");
        assert_eq!(
            stored.as_deref(),
            Some(current.as_str()),
            "case {:?}: expected the stored role to be {current}, got {stored:?}",
            row.case
        );
    }
}
