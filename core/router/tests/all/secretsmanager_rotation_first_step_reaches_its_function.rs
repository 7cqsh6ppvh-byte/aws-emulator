// SPDX-License-Identifier: CC0-1.0

//! A rotation's FIRST step reaches the rotation function, and the run it makes is readable where
//! a client reads a function's log: the function's own log group in Amazon CloudWatch Logs.
//!
//! RULE under test: **`RotateSecret` "configures and starts the asynchronous process of rotating
//! the secret" (`smithy_query(query="operation",operation="RotateSecret")`), so starting the
//! rotation IS the first invocation of the rotation function — Secrets Manager holds that
//! invocation back by no span of its own — and the run it makes delivers its records to the group
//! the function logs to: the one its `LoggingConfig` names, else the default
//! `/aws/lambda/<function name>`
//! (`smithy_query(query="doc",shape="LoggingConfig",member="LogGroup")`), which nothing holds
//! until that first run creates it.** A call that asks NOT to rotate now reaches the function the
//! same way, with the one step such a call tests the configuration with: "If you set
//! RotateImmediately to false, Secrets Manager tests the rotation configuration by running the
//! testSecret step of the Lambda rotation function" (`RotateSecretRequest$RotateImmediately`);
//! a call that asks to rotate reaches it with the first of the four rotation steps.
//!
//! That pair of reads is how a client learns a rotation happened at all. The log group is the
//! only place a run of someone else's code leaves a trace, and a client discovers it through
//! `DescribeLogGroups` on the function's name — to tail it, to put a retention policy on it, or
//! to delete it when it tears the estate down. A rotation whose function is never reached leaves
//! no group, so such a client reads the opposite of what it asked for: that the function it
//! configured never ran. Every span a service adds ahead of that first invocation is a span in
//! which what the rotation needs can be taken away by the very client that asked for it — the
//! function it hands over and then deletes on teardown — which is why the invocation belongs to
//! the serving of the call rather than to a lead-in after it.
//!
//! The rows differ along what the rule generalises over: whether the call asks to rotate
//! immediately (so the first step is `createSecret`), states that ask explicitly, or asks for the
//! configuration to be tested instead (so the step is `testSecret`); which managed runtime runs
//! the function, since the delivery of a run's log is the HOST's; where the function's log goes
//! (the default group for its name, and one its `LoggingConfig` names); and how the rotation
//! states its rules (`AutomaticallyAfterDays`, a `cron()` schedule and a `rate()` one).
//!
//! Five crates have to agree for the rule to hold — CloudFormation provisions the execution role
//! and the function, IAM answers for that role, AWS Lambda holds the function's resource policy
//! and runs it, Secrets Manager reads that policy and drives the rotation, Amazon CloudWatch Logs
//! holds the group the run's records land in — so the suite lives here rather than in any one of
//! them. The assembled-emulator wire harness, the deploy-and-wait and the group readers are the
//! ones [`crate::cloudformation_lambda_function_log_destination`] owns, and the version token is
//! [`crate::secretsmanager_rotation_function_is_tested_and_validated`]'s, reused rather than
//! copied.
//!
//! No expected value here comes from a recording: each row's function id is read out of its own
//! stack's published `Ref`, the group name is computed from what the row declared, and the lines
//! asserted on are the ones this suite's own handler writes. Every wait looks again for the state
//! it waits on, nothing sleeps a span of its own and nothing asserts on elapsed time; nor does
//! any row race one request of its own against another, which would make the verdict a question
//! of how fast the host runs rather than of what the services do.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_lambda_function_log_destination::{
    dispatch, emulator, given_stack_function, groups_named, lambda, logs_policy,
    messages_at_least, trust_policy, DEFAULT_GROUP_PREFIX, FUNCTION_TIMEOUT, REGION,
    REPORT_PREFIX,
};
// The 32-character `ClientRequestToken` this crate already builds for a Secrets Manager version
// id, rather than a second copy of the same shape.
use crate::secretsmanager_rotation_function_is_tested_and_validated::token;

/// The service principal Secrets Manager invokes a rotation function as: "ensure that the
/// function policy grants access to the principal `secretsmanager.amazonaws.com`" (Secrets
/// Manager User Guide, *Permissions for rotation*).
const SERVICE_PRINCIPAL: &str = "secretsmanager.amazonaws.com";

/// The action a rotation needs on the function: "you also need `lambda:InvokeFunction`
/// permissions on the rotation function" (`RotateSecret`, the Secrets Manager Smithy model).
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The statement id the grant below is written under.
const STATEMENT_ID: &str = "secretsmanager-rotation";

/// The step a rotation's FIRST invocation carries: "Secrets Manager calls the Lambda rotation
/// function four times, each time with a different value for the Step parameter" (Secrets Manager
/// User Guide, *How rotation works*), of which `createSecret` is the first.
const FIRST_ROTATION_STEP: &str = "createSecret";

/// The one step a call that asks NOT to rotate now reaches the function with
/// (`RotateSecretRequest$RotateImmediately`).
const TEST_STEP: &str = "testSecret";

/// What the handler prints in front of the step its event carried, so the record of one
/// invocation can be told from anything else in the group.
const PRINTED_PREFIX: &str = "rotation step ";

/// The value every secret below is created with. Nothing here reads it back: what is under test
/// is that the function RAN, not what it wrote.
const INITIAL_VALUE: &str = "the-credential-before-any-rotation";

/// The status `AddPermission` answers a written statement with: AWS answers it 201 Created
/// (`smithy_query(query="operation",operation="AddPermission")`).
const PERMISSION_WRITTEN_STATUS: u16 = 201;

/// How many records of ONE run have to be in the group for the assertions below: the line the
/// handler printed, and the runtime's own closing frame.
const RECORDS_PER_RUN: usize = 2;

/// The python rotation handler: it prints the step its event carried and answers it.
const PYTHON_HANDLER: &str = r#"
def handler(event, context):
    print("rotation step %s" % event["Step"])
    return {"step": event["Step"]}
"#;

/// The node rotation handler, writing the same record.
const NODE_HANDLER: &str = r#"
exports.handler = async (event) => {
  console.log("rotation step " + event.Step);
  return { step: event.Step };
};
"#;

/// The managed runtimes the rows run their function on.
const PYTHON_RUNTIME: &str = "python3.12";
const NODE_RUNTIME: &str = "nodejs20.x";

/// The logical ids the template declares.
const ROLE_ID: &str = "RotationRole";
const FUNCTION_ID: &str = "Rotator";

/// Where a row's function sends the records of its runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    /// The function declares no `LoggingConfig`, so it logs to the default group for its name.
    Default,
    /// Its `LoggingConfig` names this group, and nothing has created it.
    Named(&'static str),
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The handler's source, and the runtime that runs it.
    handler: &'static str,
    runtime: &'static str,
    /// Where the function logs.
    destination: Destination,
    /// What the call says about rotating now: `None` leaves the member off the request
    /// altogether, which is the same ask as `Some(true)`.
    rotate_immediately: Option<bool>,
    /// The `RotationRules` the call states, as a client spells them.
    rules: fn() -> Value,
}

impl Row {
    /// The group this row's runs are delivered to, given the function id the stack published.
    fn expected_group(&self, function: &str) -> String {
        match self.destination {
            Destination::Default => format!("{DEFAULT_GROUP_PREFIX}{function}"),
            Destination::Named(name) => name.to_string(),
        }
    }

    /// Whether this row's call asks for the configuration to be TESTED rather than for a
    /// rotation to run now.
    fn tests_the_configuration(&self) -> bool {
        self.rotate_immediately == Some(false)
    }

    /// The step the FIRST invocation of this row's call carries.
    fn first_step(&self) -> &'static str {
        if self.tests_the_configuration() {
            TEST_STEP
        } else {
            FIRST_ROTATION_STEP
        }
    }

    /// The template this row deploys: the execution role, and the function pointed at its
    /// destination.
    fn template(&self) -> String {
        let mut function_properties = serde_json::Map::new();
        function_properties.insert("Role".to_string(), json!({ "Fn::GetAtt": [ROLE_ID, "Arn"] }));
        function_properties.insert("Runtime".to_string(), json!(self.runtime));
        function_properties.insert("Handler".to_string(), json!("index.handler"));
        function_properties.insert("Timeout".to_string(), json!(FUNCTION_TIMEOUT));
        function_properties.insert("Code".to_string(), json!({ "ZipFile": self.handler }));
        if let Destination::Named(name) = self.destination {
            function_properties.insert("LoggingConfig".to_string(), json!({ "LogGroup": name }));
        }

        let mut resources = serde_json::Map::new();
        resources.insert(
            ROLE_ID.to_string(),
            json!({
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust_policy(),
                    "Policies": [{
                        "PolicyName": "basic-execution",
                        "PolicyDocument": logs_policy()
                    }]
                }
            }),
        );
        resources.insert(
            FUNCTION_ID.to_string(),
            json!({
                "Type": "AWS::Lambda::Function",
                "Properties": Value::Object(function_properties)
            }),
        );

        json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Resources": Value::Object(resources),
            "Outputs": { "FunctionName": { "Value": { "Ref": FUNCTION_ID } } }
        })
        .to_string()
    }
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a python function rotated now by a call that states no ask at all, logging to \
                   the default group for its name",
            handler: PYTHON_HANDLER,
            runtime: PYTHON_RUNTIME,
            destination: Destination::Default,
            rotate_immediately: None,
            rules: || json!({ "AutomaticallyAfterDays": 30 }),
        },
        Row {
            case: "a node function rotated now by a call that asks for it, logging to a group its \
                   own configuration names",
            handler: NODE_HANDLER,
            runtime: NODE_RUNTIME,
            destination: Destination::Named("/xsvc/rotation-first-step/rotated-now"),
            rotate_immediately: Some(true),
            rules: || json!({ "ScheduleExpression": "rate(10 days)" }),
        },
        Row {
            case: "a node function whose configuration is tested, logging to the default group \
                   for its name",
            handler: NODE_HANDLER,
            runtime: NODE_RUNTIME,
            destination: Destination::Default,
            rotate_immediately: Some(false),
            rules: || json!({ "ScheduleExpression": "cron(0 16 1 * ? *)" }),
        },
        Row {
            case: "a python function whose configuration is tested, logging to a group its own \
                   configuration names",
            handler: PYTHON_HANDLER,
            runtime: PYTHON_RUNTIME,
            destination: Destination::Named("/xsvc/rotation-first-step/tested"),
            rotate_immediately: Some(false),
            rules: || json!({ "AutomaticallyAfterDays": 7 }),
        },
    ]
}

/// One Secrets Manager call over its `awsJson1_1` wire.
async fn secretsmanager(
    router: &MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let answered = dispatch(
        router,
        "secretsmanager",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("secretsmanager.{operation}")),
        ],
        bytes::Bytes::from(request.to_string()),
    )
    .await;
    (answered.status, answered.json())
}

/// The same, requiring the 200 the operation answers.
async fn secretsmanager_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, answered) = secretsmanager(router, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// Grant Secrets Manager the invocation of `function` — the `AddPermission` a client makes beside
/// every rotation function, since a rotation that service may not invoke is one it refuses to
/// start at all.
async fn given_invoke_grant(router: &MultiServiceRouter, case: &str, function: &str) {
    let granted = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(json!({
            "StatementId": STATEMENT_ID,
            "Action": INVOKE_ACTION,
            "Principal": SERVICE_PRINCIPAL,
        })),
    )
    .await;
    assert_eq!(
        granted.status, PERMISSION_WRITTEN_STATUS,
        "case {case:?}: expected HTTP {PERMISSION_WRITTEN_STATUS} from AddPermission on \
         {function:?}, got {} with {:?}",
        granted.status,
        granted.text()
    );
}

/// Drive one row to its verdict: deploy the rotation function, configure the rotation on a secret
/// through it, and read the function's own log group back.
async fn a_rotation_reaches_its_function(row: &Row, index: usize) {
    let case = row.case;
    let router = emulator();
    let account = engine::emulator_account_id();

    // 1. The estate a client holding a rotation function has: the execution role, the function,
    // and the grant that lets Secrets Manager invoke it.
    let stack = format!("rotation-first-step-{index}");
    let function = given_stack_function(&router, case, &stack, &row.template()).await;
    let function_arn = format!("arn:aws:lambda:{REGION}:{account}:function:{function}");
    given_invoke_grant(&router, case, &function).await;

    // 2. Nothing has run, so CloudWatch Logs holds no group for the function yet: the ABSENCE of
    // the group here is what makes its presence below evidence that the run happened.
    let group = row.expected_group(&function);
    let before = groups_named(&router, case, &group).await;
    assert!(
        before.is_empty(),
        "case {case:?}: expected no log group {group:?} before the rotation, got {before:?}"
    );

    // 3. The secret, and the rotation configured on it through that function.
    let secret_name = format!("rotation-first-step-{index}");
    let created = secretsmanager_ok(
        &router,
        case,
        "CreateSecret",
        &json!({
            "Name": secret_name,
            "SecretString": INITIAL_VALUE,
            "ClientRequestToken": token(&format!("first{index}")),
        }),
    )
    .await;
    let secret_arn = created
        .get("ARN")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: CreateSecret published no ARN: {created}"))
        .to_string();

    let mut request = json!({
        "SecretId": secret_arn,
        "RotationLambdaARN": function_arn,
        "RotationRules": (row.rules)(),
    });
    if let Some(immediately) = row.rotate_immediately {
        request["RotateImmediately"] = json!(immediately);
    }
    let started = secretsmanager_ok(&router, case, "RotateSecret", &request).await;
    assert_eq!(
        started.get("ARN").and_then(Value::as_str),
        Some(secret_arn.as_str()),
        "case {case:?}: expected RotateSecret to answer the secret's own ARN, got {started}"
    );

    // 4. The run the call started, read where a client reads a function's log: the group the
    // function logs to holds the record the handler wrote for the step it was invoked with, and
    // the platform's own closing frame for that run.
    let printed = format!("{PRINTED_PREFIX}{}", row.first_step());
    let held = messages_at_least(&router, &group, RECORDS_PER_RUN).await;
    assert!(
        held.iter().any(|message| message.contains(&printed)),
        "case {case:?}: expected the group {group:?} to hold {printed:?} for the step the call \
         invoked, got {held:?}"
    );
    assert!(
        held.iter().any(|message| message.contains(REPORT_PREFIX)),
        "case {case:?}: expected the group {group:?} to hold a {REPORT_PREFIX:?} record for that \
         run, got {held:?}"
    );

    // 5. ... and what a client discovers by that name is exactly one group: the run's own
    // delivery brought it into being, so `DescribeLogGroups` narrowed to it resolves it and a
    // teardown that deletes it by name has something to delete.
    let resolved = groups_named(&router, case, &group).await;
    assert_eq!(
        resolved.len(),
        1,
        "case {case:?}: expected DescribeLogGroups for {group:?} to resolve exactly 1 group after \
         the rotation, got {resolved:?}"
    );
}

/// RULE, for a call that asks for a rotation NOW: the first of the four rotation steps reaches
/// the function, and the group that run logs to is there for a client to find.
#[tokio::test]
async fn a_rotation_invokes_its_functions_first_step_and_leaves_its_log_group_behind() {
    for (index, row) in rows().iter().enumerate() {
        if !row.tests_the_configuration() {
            a_rotation_reaches_its_function(row, index).await;
        }
    }
}

/// RULE, for a call that asks for the configuration to be TESTED instead: the one test step
/// reaches the function the same way, and leaves the same group behind.
#[tokio::test]
async fn a_tested_rotation_configuration_invokes_its_functions_test_step() {
    for (index, row) in rows().iter().enumerate() {
        if row.tests_the_configuration() {
            a_rotation_reaches_its_function(row, index).await;
        }
    }
}
