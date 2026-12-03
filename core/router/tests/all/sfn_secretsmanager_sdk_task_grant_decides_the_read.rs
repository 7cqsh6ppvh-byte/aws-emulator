// SPDX-License-Identifier: CC0-1.0

//! WHAT a Step Functions `Task` state whose `Resource` names a Secrets Manager operation
//! through the AWS SDK integration family puts out, and what it puts out when the
//! execution role may not make that call — driven across the three services the question
//! spans, mounted on ONE engine exactly as `core/router/src/lib.rs` mounts them.
//!
//! RULE: a `Task` state whose `Resource` is `arn:<partition>:states:::aws-sdk:<service>:
//! <apiAction>` RUNS that operation of that service as the state machine's execution
//! role, and the operation's own answer document becomes the state's result — shaped by
//! `ResultSelector` and placed by `ResultPath`; a call the role's identity-based policies
//! do not allow is not made, and reaches the state as the invoked service's base SDK
//! exception carrying that service's own authorization sentence, which a `Catch` of the
//! state puts under its own `ResultPath` so the execution still reaches a terminal
//! SUCCESS — and for an EXPRESS state machine `StartSyncExecution` reports that terminal
//! status and the final output inline, in the one call.
//!
//! Where each half comes from:
//!
//! * The AWS SDK integration family names an operation of a service by that service's SDK
//!   token and the operation in lowerCamelCase, and performs it: the action the role is
//!   judged by is the one that operation publishes (`secretsmanager:GetSecretValue` for
//!   `GetSecretValue`) over the ARN of the secret its `@required` `SecretId` names
//!   (`smithy_query(query="operation",operation="GetSecretValue,DescribeSecret,
//!   ListSecretVersionIds",model_path="services/
//!   service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/
//!   com-amazonaws-secretsmanager-secretsmanager.json")`).
//! * No operation of that model declares an access error of its own, so a call its caller
//!   may not make is answered with the AWS-common `AccessDeniedException` under the
//!   client-error status every error of that model carries, which its client deserializes
//!   into the service's base exception — `SecretsManager.SecretsManagerException` as a
//!   `Task` state reports it.
//! * `StartSyncExecution` answers `status`, `output`, `error` and `cause` for the run it
//!   just completed (`smithy_query(query="operation",operation="StartSyncExecution")`),
//!   which is how an EXPRESS run's result is observed at all.
//!
//! The rows differ along what the rule generalises over: WHICH operation of the service
//! the `Resource` names — a metadata read, a value read and a version listing, three
//! different answer documents — and so which action the role must carry; and, for the
//! lifecycle test, whether the role carries that action at the moment the identical
//! `StartSyncExecution` is made.
//!
//! Three crates have to agree for the rule to hold — Step Functions assumes the role and
//! makes the call, IAM holds the documents the call is judged against, and Secrets Manager
//! holds the secret and serves the call — so the suite lives here rather than in any of
//! them. The IAM caller, the trust document, the Step Functions caller, the statement
//! builders and the reading of a refusal's session principal and metadata are
//! `crate::sfn_task_target_authorization`'s; `tests/all/main.rs` is one crate root, so this
//! suite mounts the services the question needs and borrows the rest.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The Secrets Manager `awsJson1_1` caller this suite's setup needs already lives in this
// test binary's crate root, so it is borrowed rather than written a second time.
use crate::secretsmanager_rotation_function_is_tested_and_validated::secretsmanager_ok;
use crate::sfn_task_target_authorization::{
    allow, iam, logs_only, masked, refusal_metadata, role, session_principal, sfn, string,
    REFUSAL_CODE, REGION,
};

/// The status Secrets Manager answers a call its caller may not make with: every error of
/// that model carries `httpError` 400, and it declares no access error of its own, so the
/// AWS-common refusal is answered under the same client-error status.
const REFUSED_STATUS: u16 = 400;

/// The class a refused Secrets Manager call reaches a `Task` state as: the base exception
/// of the client the AWS SDK integration family is served by, which is what an answer that
/// service's model names no error shape for is deserialized into.
const REFUSAL_ERROR: &str = "SecretsManager.SecretsManagerException";

/// The name the current AWS SDK's own client gives this service, which is what the
/// metadata of a refusal it rendered reports the service under.
const REFUSAL_SERVICE: &str = "SecretsManager";

/// The value every secret below holds.
const SECRET_TEXT: &str = "guarded-value";

/// The name the crate root's `role` writes a role's inline document under, which is what a
/// later `PutRolePolicy` has to name to REPLACE that document rather than add a second one
/// beside it.
const POLICY_NAME: &str = "inline";

/// Step Functions, IAM and Secrets Manager over ONE engine: the state machine's role lives
/// in IAM, the secret lives in Secrets Manager, and Step Functions assumes the role and
/// makes the call.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_sfn_awsstepfunctions::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// The `ClientRequestToken` a create stakes its first version under: "If you generate a
/// raw HTTP request to the Secrets Manager service endpoint, then you must generate a
/// ClientRequestToken and include it in the request"
/// (`CreateSecretRequest$ClientRequestToken`), which no SDK client filled in for a request
/// written here, padded to the modelled 32-character minimum of `ClientRequestTokenType`
/// (`smithy_query(query="shape",shape="ClientRequestTokenType",model_path="services/
/// service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/
/// com-amazonaws-secretsmanager-secretsmanager.json")`).
fn version_token(name: &str) -> String {
    format!("{name:0<32}")
}

/// A secret holding [`SECRET_TEXT`]; answers its name and the ARN the owning service
/// minted for it, which is what a policy names it by.
async fn secret(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let created = secretsmanager_ok(
        router,
        "setup",
        REGION,
        "CreateSecret",
        &json!({
            "Name": name,
            "SecretString": SECRET_TEXT,
            "ClientRequestToken": version_token(name),
        }),
    )
    .await;
    (string(&created, "Name"), string(&created, "ARN"))
}

/// The identity-based document carrying `statements`, as a role holds one.
fn document(statements: Vec<Value>) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// Write `statements` as the execution role's inline document, replacing whatever it
/// carried: this is how a grant is ADDED to a role that already exists.
async fn grant(router: &MultiServiceRouter, role_name: &str, statements: Vec<Value>) {
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyName", POLICY_NAME.to_string()),
            ("PolicyDocument", document(statements).to_string()),
        ],
    )
    .await;
}

/// A one-state definition whose `Task` runs `resource` against the secret the execution's
/// own input names, shapes the answer with `selector`, puts it at `$.result`, and catches
/// every failure into `$.caught` — so the run reaches a terminal SUCCESS either way and
/// `StartSyncExecution` reports which of the two happened.
fn one_call(resource: &str, selector: Value) -> String {
    json!({
        "StartAt": "Call",
        "States": {
            "Call": {
                "Type": "Task",
                "Resource": resource,
                "Parameters": { "SecretId.$": "$.secret" },
                "ResultSelector": selector,
                "ResultPath": "$.result",
                "Catch": [{
                    "ErrorEquals": ["States.ALL"],
                    "ResultPath": "$.caught",
                    "Next": "Done",
                }],
                "End": true,
            },
            "Done": { "Type": "Succeed" },
        },
    })
    .to_string()
}

/// The denied-then-granted shape this suite's lifecycle test drives: read the secret's
/// METADATA, then read its VALUE, each state's answer under its own member, with the value
/// read's failure caught so the run still ends in a success whose output says what
/// happened.
fn describe_then_read() -> String {
    json!({
        "StartAt": "Describe",
        "States": {
            "Describe": {
                "Type": "Task",
                "Resource": task_resource("describeSecret"),
                "Parameters": { "SecretId.$": "$.secret" },
                "ResultSelector": { "name.$": "$.Name" },
                "ResultPath": "$.meta",
                "Next": "Read",
            },
            "Read": {
                "Type": "Task",
                "Resource": task_resource("getSecretValue"),
                "Parameters": { "SecretId.$": "$.secret" },
                "ResultSelector": { "value.$": "$.SecretString" },
                "ResultPath": "$.read",
                "Catch": [{
                    "ErrorEquals": ["States.ALL"],
                    "ResultPath": "$.caught",
                    "Next": "Done",
                }],
                "End": true,
            },
            "Done": { "Type": "Succeed" },
        },
    })
    .to_string()
}

/// An EXPRESS state machine running `written` under `role_arn`; answers its ARN.
async fn express(
    router: &MultiServiceRouter,
    name: &str,
    written: &str,
    role_arn: &str,
) -> String {
    let created = sfn(
        router,
        "CreateStateMachine",
        &json!({
            "name": name,
            "definition": written,
            "roleArn": role_arn,
            "type": "EXPRESS",
        }),
    )
    .await;
    string(&created, "stateMachineArn")
}

/// Run `machine_arn` to completion in the one call an EXPRESS workflow is run by, require
/// the terminal success the `Catch` guarantees either way, and answer the document it put
/// out.
async fn ran(
    router: &MultiServiceRouter,
    machine_arn: &str,
    input: &Value,
    case: &str,
) -> Value {
    let answered = sfn(
        router,
        "StartSyncExecution",
        &json!({ "stateMachineArn": machine_arn, "input": input.to_string() }),
    )
    .await;
    assert_eq!(
        string(&answered, "status"),
        "SUCCEEDED",
        "case {case:?}: expected the run to reach a terminal success, got {answered:?}"
    );
    match answered.get("output").and_then(Value::as_str) {
        Some(text) => serde_json::from_str(text).unwrap_or_else(|error| {
            panic!("case {case:?}: expected JSON output, got {error} in {answered:?}")
        }),
        None => panic!("case {case:?}: expected the run's own output in {answered:?}"),
    }
}

/// The `Resource` the AWS SDK integration family names one operation of this service by:
/// that family's token for the service — its SDK id lower-cased with the space dropped —
/// and the operation in lowerCamelCase.
fn task_resource(operation: &str) -> String {
    format!("arn:aws:states:::aws-sdk:secretsmanager:{operation}")
}

/// The whole sentence Secrets Manager words a call the role may not make with: the SESSION
/// of the role the call was made as, the action the operation publishes, and the ARN of the
/// secret the request named — then the metadata the client that served `operation` writes,
/// with the refused request's id masked.
fn expected_refusal(
    role_arn: &str,
    cause: &str,
    action: &str,
    operation: &str,
    secret_arn: &str,
) -> String {
    let principal = session_principal(role_arn, cause);
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {secret_arn} \
         because no identity-based policy allows the {action} action{}",
        refusal_metadata(
            &task_resource(operation),
            REFUSAL_SERVICE,
            REFUSAL_CODE,
            REFUSED_STATUS,
        )
    )
}

/// One row: the operation the `Resource` names, the action it publishes, the member its
/// `ResultSelector` reads out of the answer, and what that member must carry.
struct Row {
    case: &'static str,
    operation: &'static str,
    action: &'static str,
    /// The member of the ANSWER the selector reads, as that model spells it.
    answer_member: &'static str,
    /// The member the selector writes it under.
    put_under: &'static str,
}

/// The three rows, each a different answer document of the same service, read through the
/// same family.
fn rows(secret_name: &str, secret_arn: &str) -> Vec<(Row, String)> {
    vec![
        (
            Row {
                case: "a metadata read",
                operation: "describeSecret",
                action: "secretsmanager:DescribeSecret",
                answer_member: "Name",
                put_under: "name",
            },
            secret_name.to_string(),
        ),
        (
            Row {
                case: "a value read",
                operation: "getSecretValue",
                action: "secretsmanager:GetSecretValue",
                answer_member: "SecretString",
                put_under: "value",
            },
            SECRET_TEXT.to_string(),
        ),
        (
            // The version listing is the entry this issue did not cite: the same family,
            // the same secret, a third answer document.
            Row {
                case: "a version listing",
                operation: "listSecretVersionIds",
                action: "secretsmanager:ListSecretVersionIds",
                answer_member: "ARN",
                put_under: "arn",
            },
            secret_arn.to_string(),
        ),
    ]
}

/// A `Task` state's AWS SDK call to Secrets Manager is MADE when the execution role
/// carries the action it publishes, and the operation's own answer becomes the state's
/// result.
#[tokio::test]
async fn an_aws_sdk_secretsmanager_task_puts_out_the_operations_own_answer() {
    let router = emulator();
    let (secret_name, secret_arn) = secret(&router, "sdk-task-granted").await;
    let table = rows(&secret_name, &secret_arn);
    // Every row's own action, so a row added to the table exercises the GRANTED path
    // rather than silently becoming a refusal.
    let mut statements = vec![logs_only()];
    statements.extend(
        table
            .iter()
            .map(|(row, _)| allow(row.action, &secret_arn)),
    );
    let role_arn = role(&router, "SfnSecretsGrantedRole", &document(statements)).await;

    for (index, (row, expected)) in table.into_iter().enumerate() {
        let case = row.case;
        let machine_arn = express(
            &router,
            &format!("secrets-granted-{index}"),
            &one_call(
                &task_resource(row.operation),
                json!({ format!("{}.$", row.put_under): format!("$.{}", row.answer_member) }),
            ),
            &role_arn,
        )
        .await;
        let produced = ran(
            &router,
            &machine_arn,
            &json!({ "secret": secret_arn.clone() }),
            case,
        )
        .await;
        assert!(
            produced.get("caught").is_none(),
            "case {case:?}: expected the call the role is granted to be made, got {produced:?}"
        );
        let carried = produced
            .get("result")
            .and_then(|result| result.get(row.put_under))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a {} in {produced:?}", row.put_under)
            });
        assert_eq!(
            carried, expected,
            "case {case:?}: expected the answer's {} to be {expected:?}, got {carried:?}",
            row.answer_member
        );
    }
}

/// A `Task` state's AWS SDK call to Secrets Manager the execution role may NOT make is not
/// made: it reaches the state as that service's base SDK exception with its own
/// authorization sentence, which the state's `Catch` puts out.
#[tokio::test]
async fn a_secretsmanager_sdk_task_the_role_may_not_make_is_caught_as_the_services_refusal() {
    let router = emulator();
    let (secret_name, secret_arn) = secret(&router, "sdk-task-denied").await;
    // The role may write its logs and nothing else: every row's action is withheld.
    let role_arn = role(&router, "SfnSecretsDeniedRole", &document(vec![logs_only()])).await;

    for (index, (row, _)) in rows(&secret_name, &secret_arn).into_iter().enumerate() {
        let case = row.case;
        let machine_arn = express(
            &router,
            &format!("secrets-denied-{index}"),
            &one_call(
                &task_resource(row.operation),
                json!({ format!("{}.$", row.put_under): format!("$.{}", row.answer_member) }),
            ),
            &role_arn,
        )
        .await;
        let produced = ran(
            &router,
            &machine_arn,
            &json!({ "secret": secret_arn.clone() }),
            case,
        )
        .await;
        assert!(
            produced.get("result").is_none(),
            "case {case:?}: expected no answer for a call that was never made, got {produced:?}"
        );
        let caught = produced
            .get("caught")
            .unwrap_or_else(|| panic!("case {case:?}: expected a caught failure in {produced:?}"));
        assert_eq!(
            string(caught, "Error"),
            REFUSAL_ERROR,
            "case {case:?}: expected {REFUSAL_ERROR:?}, got {caught:?}"
        );
        let cause = string(caught, "Cause");
        assert_eq!(
            masked(&cause),
            expected_refusal(&role_arn, &cause, row.action, row.operation, &secret_arn),
            "case {case:?}: expected the service's own authorization sentence, got {cause:?}"
        );
    }
}

/// The lifecycle the pattern exists to express: with the role granted only the METADATA
/// read, the identical EXPRESS run describes the secret and CATCHES the value read's
/// refusal; once the value read is granted on the same role, the identical call reads the
/// value and catches nothing.
#[tokio::test]
async fn adding_the_value_read_to_the_role_repairs_the_identical_sync_execution() {
    let router = emulator();
    let (secret_name, secret_arn) = secret(&router, "sdk-task-lifecycle").await;
    let role_name = "SfnSecretsLifecycleRole";
    let role_arn = role(
        &router,
        role_name,
        &document(vec![
            logs_only(),
            allow("secretsmanager:DescribeSecret", &secret_arn),
        ]),
    )
    .await;
    let machine_arn = express(
        &router,
        "secrets-lifecycle",
        &describe_then_read(),
        &role_arn,
    )
    .await;
    let input = json!({ "secret": secret_arn.clone() });

    let case = "the role granted only the metadata read";
    let produced = ran(&router, &machine_arn, &input, case).await;
    let described = produced
        .get("meta")
        .and_then(|meta| meta.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected meta.name in {produced:?}"));
    assert_eq!(
        described, secret_name,
        "case {case:?}: expected the metadata read to name the secret, got {described:?}"
    );
    assert!(
        produced.get("read").is_none(),
        "case {case:?}: expected no value for a read the role may not make, got {produced:?}"
    );
    let caught = produced
        .get("caught")
        .unwrap_or_else(|| panic!("case {case:?}: expected a caught failure in {produced:?}"));
    assert_eq!(
        string(caught, "Error"),
        REFUSAL_ERROR,
        "case {case:?}: expected {REFUSAL_ERROR:?}, got {caught:?}"
    );
    let cause = string(caught, "Cause");
    assert_eq!(
        masked(&cause),
        expected_refusal(
            &role_arn,
            &cause,
            "secretsmanager:GetSecretValue",
            "getSecretValue",
            &secret_arn,
        ),
        "case {case:?}: expected the service's own authorization sentence, got {cause:?}"
    );

    // The same role, now carrying the value read as well: nothing else about the request
    // changes.
    grant(
        &router,
        role_name,
        vec![
            logs_only(),
            allow("secretsmanager:DescribeSecret", &secret_arn),
            allow("secretsmanager:GetSecretValue", &secret_arn),
        ],
    )
    .await;

    let case = "the same run once the value read is granted";
    let produced = ran(&router, &machine_arn, &input, case).await;
    assert!(
        produced.get("caught").is_none(),
        "case {case:?}: expected nothing caught once the grant is added, got {produced:?}"
    );
    let read = produced
        .get("read")
        .and_then(|read| read.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected read.value in {produced:?}"));
    assert_eq!(
        read, SECRET_TEXT,
        "case {case:?}: expected the secret's own value, got {read:?}"
    );
    let described = produced
        .get("meta")
        .and_then(|meta| meta.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected meta.name in {produced:?}"));
    assert_eq!(
        described, secret_name,
        "case {case:?}: expected the metadata read to still name the secret, got {described:?}"
    );
}
