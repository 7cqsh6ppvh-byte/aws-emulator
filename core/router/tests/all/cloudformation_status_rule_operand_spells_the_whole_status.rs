// SPDX-License-Identifier: CC0-1.0

//! WHICH stack-status-change rule a CloudFormation status change is handed to, observed where an
//! operator observes it: on the AWS Lambda function an EventBridge rule on the account's default
//! bus invokes, which writes what it was handed into Amazon DynamoDB.
//!
//! The rule pinned here: **a string operand of an EventBridge event pattern matches the WHOLE
//! value of the member it is written against, so a rule whose pattern pins
//! `detail.status-details.status` is handed every `aws.cloudformation` / "CloudFormation Stack
//! Status Change" event whose status is exactly the string it names, and no event of any other
//! status — whatever that other status spells of it: a longer status the operand is a prefix,
//! suffix or interior substring of, the same letters in another case, or the same letters with
//! space around them.** The function target of the matching rule, admitted by its own resource
//! policy, really runs on the envelope it was handed, and the function target of every near-miss
//! rule is handed nothing of that status.
//!
//! Six crates have to agree for that to hold — CloudFormation runs the operation and publishes the
//! status it reached, AWS Systems Manager is what refuses the parameter value its own
//! `AllowedPattern` does not admit, EventBridge matches the published event against the rules of
//! the bus and hands it over, Lambda decides each invocation against the function's policy and then
//! RUNS it, DynamoDB serves the table the handler writes, and IAM answers for the execution role —
//! so the suite lives here rather than in any one of them, over the whole `build_router` service
//! set the binary serves. Nothing is asserted on an emulator internal: every observation is a
//! client call.
//!
//! The rows differ along what the rule generalises over: HOW an operand falls short of spelling the
//! status whole — a status the reached one ends with (`ROLLBACK_COMPLETE` against a failed update's
//! `UPDATE_ROLLBACK_COMPLETE`, the recorded case), a status the reached one is the beginning of
//! (`UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS`), a proper prefix, a proper suffix, an interior
//! substring, the same letters case-shifted, and the same letters padded with a space. The
//! statuses themselves are the model's own (`smithy_query query=shape shape=StackStatus` of the
//! CloudFormation model).
//!
//! Each half has its own positive control, so a quiet table cannot pass as a withheld near miss:
//! the rules that DO spell a reached status whole write through one function, and the near-miss
//! rules write through ANOTHER function that one further rule — spelling a third status the same
//! stack reaches whole — also targets, so that function is shown to be wired and writing while it
//! is shown to hold nothing for the statuses its near-miss rules name.
//!
//! What is not asserted here, because a sibling suite asserts it:
//! [`crate::cloudformation_stack_status_change_events`] pins the whole published `detail` against
//! what a `DescribeStackEvents` of the same instant reports, through QUEUE targets, and
//! [`crate::cloudformation_rollback_status_change_reaches_its_lambda_target`] pins a rollback's own
//! event reaching the function of the rule keyed on exactly that status (its handler is reused
//! here). What only this suite reaches is the SHAPE of the operand that decides the match.
//!
//! Nothing here waits on the wall clock: a stack's terminal status is reached by looking again
//! until it holds, and the table is read again until the item a delivery owes is in it.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_rollback_status_change_reaches_its_lambda_target::WRITER_SOURCE;
use crate::query_wire::{element, form_encode, opt_element, outputs_of};

/// The Region every call below is signed for, which is the Region the stack belongs to and the
/// Region its events are published in.
const REGION: &str = "us-east-1";

/// The `source` and `detail-type` a stack's own status change is published under.
const SOURCE: &str = "aws.cloudformation";
const STACK_CHANGE: &str = "CloudFormation Stack Status Change";

/// The statuses this suite's stack really reaches, as `StackStatus` spells them: the create
/// carries through, the update is refused and rolls back, and the update reports itself in flight
/// on the way there.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_ROLLBACK_COMPLETE: &str = "UPDATE_ROLLBACK_COMPLETE";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";

/// A status this suite's stack never reaches — the conclusion of a failed CREATE, which a failed
/// UPDATE never reports — so nothing may ever be written for it.
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The statuses a stack operation settles in: there is nothing more to wait for once the stack
/// reports one of them.
const TERMINAL_STATUSES: &[&str] = &[
    "CREATE_COMPLETE",
    "CREATE_FAILED",
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
    "UPDATE_COMPLETE",
    "UPDATE_FAILED",
    "UPDATE_ROLLBACK_COMPLETE",
    "UPDATE_ROLLBACK_FAILED",
    "DELETE_COMPLETE",
    "DELETE_FAILED",
];

/// The names this suite's resources are created under.
const TABLE: &str = "cfn-operand-landings";
const ROLE_NAME: &str = "cfn-operand-writer-role";
const WRITERS_STACK: &str = "cfn-operand-writers";
const APP_STACK: &str = "cfn-operand-parameter";

/// The two functions and the MARK each writes its items behind: one for the rules that spell a
/// status WHOLE and one for every near-miss rule, so WHICH half of the contract a delivery belongs
/// to is readable from the item's own key.
const WHOLE_FUNCTION: &str = "cfn-operand-whole-writer";
const WHOLE_MARK: &str = "whole";
const NEAR_MISS_FUNCTION: &str = "cfn-operand-near-miss-writer";
const NEAR_MISS_MARK: &str = "near-miss";

/// The service principal EventBridge invokes a resource-policy-governed target as, and the action
/// such an invocation performs ("for Lambda functions, Amazon SNS topics and Amazon SQS queues,
/// EventBridge relies on resource-based policies", `PutTargets`).
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// How long the handler is allowed to run, as `Timeout` carries it.
const FUNCTION_TIMEOUT: i64 = 10;

/// How long an observation of work the clock owes waits before giving up, and how long between two
/// looks. Generous: the deadline is a safety net, never a measurement — each loop stops the instant
/// its condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long the near-miss half keeps being driven and looked at AFTER every delivery the matching
/// rules owe has arrived. What it guards against is a near-miss delivery that is merely LATER than
/// the matching one; no assertion is about how long anything took.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// The one case this suite runs, named in every assertion.
const CASE: &str = "an exact-status rule beside operands that only spell part of the status";

/// One row: a form of the operand that does NOT spell `status` whole, so the rule pinning it may
/// never be handed an event of `status`.
struct Row {
    case: &'static str,
    /// The status whose event the row's rule must not be handed.
    status: &'static str,
    /// What the row's rule pins `detail.status-details.status` to.
    operand: &'static str,
}

/// The rows: one per way an operand falls short of the status it is a near miss of. The first is
/// the recorded case — a rule keyed on the whole status `ROLLBACK_COMPLETE`, which a failed
/// update's `UPDATE_ROLLBACK_COMPLETE` ends with — and the second its mirror, a status that STARTS
/// with the reached one; both are `StackStatus` members of the model
/// (`smithy_query query=shape shape=StackStatus`). The rest are the other ways a string can hold
/// the status's letters without being the status.
const ROWS: &[Row] = &[
    Row {
        case: "the status the reached status ends with",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: ROLLBACK_COMPLETE,
    },
    Row {
        case: "the status that starts with the reached status",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: "UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS",
    },
    Row {
        case: "a proper prefix of the reached status",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: "UPDATE_ROLLBACK",
    },
    Row {
        case: "an interior substring of the reached status",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: "ROLLBACK",
    },
    Row {
        case: "the reached status case-shifted",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: "update_rollback_complete",
    },
    Row {
        case: "the reached status with a leading space",
        status: UPDATE_ROLLBACK_COMPLETE,
        operand: " UPDATE_ROLLBACK_COMPLETE",
    },
    Row {
        case: "a proper prefix of the created status",
        status: CREATE_COMPLETE,
        operand: "CREATE",
    },
    Row {
        case: "a proper suffix of the created status",
        status: CREATE_COMPLETE,
        operand: "COMPLETE",
    },
    Row {
        case: "an interior substring of the created status",
        status: CREATE_COMPLETE,
        operand: "ATE_COMPL",
    },
    Row {
        case: "the created status case-shifted",
        status: CREATE_COMPLETE,
        operand: "create_complete",
    },
    Row {
        case: "the created status with a trailing space",
        status: CREATE_COMPLETE,
        operand: "CREATE_COMPLETE ",
    },
];

/// The statuses the rules that spell a status WHOLE are keyed on: the two terminal statuses this
/// suite's stack reaches, each of which every row above is a near miss of one of.
const WHOLE_STATUSES: &[&str] = &[CREATE_COMPLETE, UPDATE_ROLLBACK_COMPLETE];

/// The emulator as it is ASSEMBLED, on one engine: the handler's own SDK call is dispatched back
/// into this same router, so the table it writes is the table this suite reads.
fn emulator() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: every call carries a credential scope so the
    // router can name the service it belongs to.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes the
/// request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire, with whatever status it answered.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> (u16, Bytes) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    (parts.status.as_u16(), body)
}

/// One `X-Amz-Target` RPC call that must answer 200, as its parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = dispatch(
        router,
        "POST",
        &format!("{signing_name}.{REGION}.amazonaws.com"),
        "/",
        &[
            (
                "content-type",
                &format!("application/x-amz-json-{json_version}"),
            ),
            ("x-amz-target", &format!("{target_prefix}.{operation}")),
            ("authorization", &authorization(signing_name)),
        ],
        Bytes::from(body.to_string()),
    )
    .await;
    let text = String::from_utf8_lossy(&answered).into_owned();
    assert_eq!(
        status, 200,
        "case {CASE:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    rpc(router, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon DynamoDB call that must answer 200.
async fn dynamodb(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        "dynamodb",
        "DynamoDB_20120810",
        "1.0",
        operation,
        body,
    )
    .await
}

/// One AWS Lambda call over its `restJson1` wire, with whatever status it answered.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let (status, answered) = dispatch(
        router,
        method,
        &format!("lambda.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::from(payload),
    )
    .await;
    let parsed: Value = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&answered).to_string()))
    };
    (status, parsed)
}

/// One awsQuery call of `signing_name` at `host` that must answer 200, as its XML body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = dispatch(
        router,
        "POST",
        host,
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization(signing_name)),
        ],
        Bytes::from(body),
    )
    .await;
    let text = String::from_utf8_lossy(&answered).into_owned();
    assert_eq!(
        status, 200,
        "case {CASE:?}: expected HTTP 200 from {signing_name} {action}, got {status} with {text}"
    );
    text
}

/// One IAM call that must answer 200.
async fn iam(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    query(router, "iam", "iam.amazonaws.com", "2010-05-08", action, members).await
}

/// One CloudFormation call that must answer 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    query(
        router,
        "cloudformation",
        &format!("cloudformation.{REGION}.amazonaws.com"),
        "2010-05-15",
        action,
        members,
    )
    .await
}

/// The table both handlers write, with one string hash key; answers the ARN DynamoDB reports.
async fn given_table(router: &MultiServiceRouter) -> String {
    let created = dynamodb(
        router,
        "CreateTable",
        &json!({
            "TableName": TABLE,
            "AttributeDefinitions": [{ "AttributeName": "pk", "AttributeType": "S" }],
            "KeySchema": [{ "AttributeName": "pk", "KeyType": "HASH" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let arn = created["TableDescription"]["TableArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateTable reports no TableArn, got {created}"))
        .to_string();
    // "You can perform read and write operations only on an ACTIVE table."
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = dynamodb(router, "DescribeTable", &json!({ "TableName": TABLE })).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "setup: DynamoDB never reported {TABLE} ACTIVE, last read {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The execution role both functions run as: trusted by Lambda, granting the one write their
/// handler makes. Answers its ARN as IAM reports it.
async fn given_role(router: &MultiServiceRouter, table_arn: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "lambda.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    let arn = element(&created, "Arn");
    let permissions = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "dynamodb:UpdateItem",
            "Resource": table_arn,
        }],
    })
    .to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE_NAME),
            ("PolicyName", "write-the-landings"),
            ("PolicyDocument", &permissions),
        ],
    )
    .await;
    arn
}

/// Deploy both writers in one stack, whose inline code CloudFormation archives into the deployment
/// package Lambda runs, and answer `(whole-status writer arn, near-miss writer arn)` once Lambda
/// reports each function invocable.
async fn given_writers(router: &MultiServiceRouter, role_arn: &str) -> (String, String) {
    let function = |name: &str, mark: &str| {
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": name,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Role": role_arn,
                "Timeout": FUNCTION_TIMEOUT,
                "Environment": { "Variables": { "TABLE": TABLE, "MARK": mark } },
                "Code": { "ZipFile": WRITER_SOURCE },
            },
        })
    };
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "WholeWriter": function(WHOLE_FUNCTION, WHOLE_MARK),
            "NearMissWriter": function(NEAR_MISS_FUNCTION, NEAR_MISS_MARK),
        },
        "Outputs": {
            "WholeArn": { "Value": { "Fn::GetAtt": ["WholeWriter", "Arn"] } },
            "NearMissArn": { "Value": { "Fn::GetAtt": ["NearMissWriter", "Arn"] } },
        },
    })
    .to_string();
    cloudformation(
        router,
        "CreateStack",
        &[("StackName", WRITERS_STACK), ("TemplateBody", &template)],
    )
    .await;
    let (reached, described) = settled(router, WRITERS_STACK).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup: expected the writers' stack to reach {CREATE_COMPLETE}, got {described}"
    );
    for name in [WHOLE_FUNCTION, NEAR_MISS_FUNCTION] {
        await_function_active(router, name).await;
    }
    let outputs = outputs_of(&described);
    let arn = |key: &str| {
        outputs
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("setup: the writers' stack publishes no {key}, {described}"))
    };
    (arn("WholeArn"), arn("NearMissArn"))
}

/// Wait until Lambda first reports `name` `Active` — the state an invocation needs.
async fn await_function_active(router: &MultiServiceRouter, name: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await;
        if status == 200 && configuration["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: Lambda never reported {name} Active, last read {status} {configuration}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// An enabled rule `name` on the default bus whose pattern pins a stack status change's status to
/// `operand`, with `function` as its one target, and the statement on that FUNCTION that admits the
/// invocation the rule makes.
async fn given_rule(
    router: &MultiServiceRouter,
    name: &str,
    operand: &str,
    function: &str,
    function_arn: &str,
) {
    let pattern = json!({
        "source": [SOURCE],
        "detail-type": [STACK_CHANGE],
        "detail": { "status-details": { "status": [operand] } },
    });
    let rule = events(
        router,
        "PutRule",
        &json!({
            "Name": name,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let rule_arn = rule["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: PutRule {name:?} reports no RuleArn, got {rule}"))
        .to_string();
    let wired = events(
        router,
        "PutTargets",
        &json!({
            "Rule": name,
            "Targets": [{ "Id": "writer", "Arn": function_arn }],
        }),
    )
    .await;
    assert_eq!(
        wired["FailedEntryCount"].as_i64(),
        Some(0),
        "setup: the function target of {name:?} must be accepted, got {wired}"
    );
    let (status_code, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(&json!({
            "StatementId": format!("{name}-invoke"),
            "Action": INVOKE_ACTION,
            "Principal": EVENTS_PRINCIPAL,
            "SourceArn": rule_arn,
        })),
    )
    .await;
    assert_eq!(
        status_code, 201,
        "setup: expected HTTP 201 from AddPermission for {name:?}, got {status_code} with {granted}"
    );
}

/// Look at the stack `name` until it reports a terminal status, and answer that status beside the
/// `DescribeStacks` answer that reported it.
///
/// The CONDITION is what is waited for, not a span: each look is a `DescribeStacks`, which is also
/// what materialises the transitions the stack's own clock owes and publishes what they owe the bus.
async fn settled(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = describe(router, name).await;
        let status = opt_element(&described, "StackStatus").unwrap_or_default();
        if TERMINAL_STATUSES.contains(&status.as_str()) {
            return (status, described);
        }
        assert!(
            Instant::now() < deadline,
            "case {CASE:?}: the stack {name:?} never settled, last read {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One `DescribeStacks` of `name`.
async fn describe(router: &MultiServiceRouter, name: &str) -> String {
    cloudformation(router, "DescribeStacks", &[("StackName", name)]).await
}

/// A template declaring one parameter whose own `AllowedPattern` admits `value` or does not:
/// "AllowedPattern — a regular expression used to validate the parameter value"
/// (`PutParameter$AllowedPattern`), which Systems Manager itself is the judge of.
fn parameter_valued(value: &str) -> String {
    json!({
        "Resources": {
            "Threshold": {
                "Type": "AWS::SSM::Parameter",
                "Properties": {
                    "Name": format!("/{APP_STACK}/threshold"),
                    "Type": "String",
                    "Value": value,
                    "AllowedPattern": "^[0-9]+$",
                },
            },
        },
    })
    .to_string()
}

/// Deploy the stack the rules watch — a create Systems Manager accepts, then an update to a value
/// its own `AllowedPattern` refuses — and answer the stack's id once the refused update has rolled
/// back.
async fn given_deployment(router: &MultiServiceRouter) -> String {
    let accepted = parameter_valued("7");
    cloudformation(
        router,
        "CreateStack",
        &[("StackName", APP_STACK), ("TemplateBody", &accepted)],
    )
    .await;
    let (created, described) = settled(router, APP_STACK).await;
    assert_eq!(
        created, CREATE_COMPLETE,
        "case {CASE:?}: expected the parameter's stack to deploy, got {described}"
    );
    let stack_id = element(&described, "StackId");

    let refused = parameter_valued("seven");
    cloudformation(
        router,
        "UpdateStack",
        &[("StackName", APP_STACK), ("TemplateBody", &refused)],
    )
    .await;
    let (rolled_back, after) = settled(router, APP_STACK).await;
    assert_eq!(
        rolled_back, UPDATE_ROLLBACK_COMPLETE,
        "case {CASE:?}: expected the refused update to roll back to {UPDATE_ROLLBACK_COMPLETE}, \
         got {rolled_back} in {after}"
    );
    stack_id
}

/// The item the table holds under `key` right now, through DynamoDB's own strongly consistent read
/// — `Value::Null` where it holds none.
async fn item(router: &MultiServiceRouter, key: &str) -> Value {
    let read = dynamodb(
        router,
        "GetItem",
        &json!({
            "TableName": TABLE,
            "Key": { "pk": { "S": key } },
            "ConsistentRead": true,
        }),
    )
    .await;
    read.get("Item").cloned().unwrap_or(Value::Null)
}

/// The key one delivery writes its item under: the writer's own MARK, the status the event reported
/// and the stack that reached it.
fn item_key(mark: &str, status: &str, stack_id: &str) -> String {
    format!("{mark}#{status}#{stack_id}")
}

/// The item the delivery of `status`'s event to the writer marked `mark` owes, looked for until it
/// is there.
///
/// Each look also asks CloudFormation about the stack, which is what drives the transitions the
/// stack's clock owes and the publication they owe the bus — so the wait is for the CONDITION
/// rather than for a span.
async fn await_item(
    router: &MultiServiceRouter,
    mark: &str,
    status: &str,
    stack_id: &str,
) -> Value {
    let key = item_key(mark, status, stack_id);
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = item(router, &key).await;
        if held.is_object() {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {CASE:?}: the rule naming {status} whole never had its Lambda target write the \
             item {key:?} the published status change owes"
        );
        describe(router, APP_STACK).await;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// How many deliveries the item `held` counts, as its own counter reports them.
fn deliveries(held: &Value) -> i64 {
    held["deliveries"]["N"]
        .as_str()
        .unwrap_or_default()
        .parse()
        .unwrap_or_default()
}

/// Keep driving the stack's clock and looking for [`QUIET_WINDOW`], so a near-miss delivery that is
/// merely LATER than the matching one is still seen. Nothing is asserted about the span itself.
async fn through_a_quiet_window(router: &MultiServiceRouter) {
    let until = Instant::now() + QUIET_WINDOW;
    while Instant::now() < until {
        describe(router, APP_STACK).await;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A stack status change reaches the function of every rule whose operand spells that status whole,
/// and the function of the rules whose operand only holds the status's letters — as a prefix, a
/// suffix, an interior substring, in another case or with space around them — is handed nothing of
/// it, while that same function is shown writing for the one status it does name whole.
#[tokio::test]
async fn an_exact_status_rule_takes_only_the_status_its_operand_spells_whole() {
    let router = emulator();
    let table_arn = given_table(&router).await;
    let role_arn = given_role(&router, &table_arn).await;
    let (whole_arn, near_miss_arn) = given_writers(&router, &role_arn).await;

    // The rules that DO spell a reached status whole, on the first writer.
    for status in WHOLE_STATUSES {
        given_rule(
            &router,
            &format!("cfn-operand-whole-{}", status.to_ascii_lowercase()),
            status,
            WHOLE_FUNCTION,
            &whole_arn,
        )
        .await;
    }
    // The near-miss writer's own positive control: a rule spelling WHOLE a third status the same
    // stack reaches, so that writer is shown to be wired and writing.
    given_rule(
        &router,
        "cfn-operand-near-miss-control",
        UPDATE_IN_PROGRESS,
        NEAR_MISS_FUNCTION,
        &near_miss_arn,
    )
    .await;
    // ...and every near-miss operand, on that same writer.
    for (index, row) in ROWS.iter().enumerate() {
        given_rule(
            &router,
            &format!("cfn-operand-near-miss-{index}"),
            row.operand,
            NEAR_MISS_FUNCTION,
            &near_miss_arn,
        )
        .await;
    }

    let stack_id = given_deployment(&router).await;

    // Each status the stack reached ran the function of the rule that spells it whole, on the
    // envelope this stack's change was published as, exactly once.
    for status in WHOLE_STATUSES {
        let written = await_item(&router, WHOLE_MARK, status, &stack_id).await;
        for (member, expected) in [
            ("status", *status),
            ("stack", stack_id.as_str()),
            ("detail_type", STACK_CHANGE),
            ("source", SOURCE),
        ] {
            let actual = written[member]["S"].as_str().unwrap_or_default();
            assert_eq!(
                actual, expected,
                "case {CASE:?}: expected the {status} delivery's {member} to be {expected:?}, got \
                 {actual:?} in {written}"
            );
        }
        let event_id = written["event_id"]["S"].as_str().unwrap_or_default();
        assert!(
            !event_id.is_empty(),
            "case {CASE:?}: the {status} envelope must carry an id, got {written}"
        );
        let counted = deliveries(&written);
        assert_eq!(
            counted, 1,
            "case {CASE:?}: one rule spells {status} whole, so it is handed over once, got \
             {counted} in {written}"
        );
    }

    // The near-miss writer is wired and writing: the rule that spells the in-flight status whole
    // reached it.
    let control = await_item(&router, NEAR_MISS_MARK, UPDATE_IN_PROGRESS, &stack_id).await;
    let controlled = deliveries(&control);
    assert!(
        controlled >= 1,
        "case {CASE:?}: the near-miss writer must be reachable — its {UPDATE_IN_PROGRESS} rule \
         names that status whole — got {controlled} in {control}"
    );

    through_a_quiet_window(&router).await;

    // ...and no near-miss operand was ever handed an event of the status it only spells part of.
    for row in ROWS {
        let key = item_key(NEAR_MISS_MARK, row.status, &stack_id);
        let held = item(&router, &key).await;
        assert_eq!(
            held,
            Value::Null,
            "case {:?}: the rule pinning {:?} must not be handed a {} event, got {held}",
            row.case,
            row.operand,
            row.status
        );
    }
    // Nothing may be written for a status this stack never reached either, on either writer.
    for mark in [WHOLE_MARK, NEAR_MISS_MARK] {
        let key = item_key(mark, ROLLBACK_COMPLETE, &stack_id);
        let held = item(&router, &key).await;
        assert_eq!(
            held,
            Value::Null,
            "case {CASE:?}: this stack never reached {ROLLBACK_COMPLETE}, so the {mark} writer may \
             hold nothing for it, got {held}"
        );
    }
    // The matching deliveries are still the single ones they were: the quiet window added none.
    for status in WHOLE_STATUSES {
        let held = item(&router, &item_key(WHOLE_MARK, status, &stack_id)).await;
        let counted = deliveries(&held);
        assert_eq!(
            counted, 1,
            "case {CASE:?}: the {status} event stays handed over once, got {counted} in {held}"
        );
    }
}
