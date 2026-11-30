// SPDX-License-Identifier: CC0-1.0

//! Re-pointing a rule target's `RoleArn` decides every delivery made after it: the role the
//! target names NOW is the identity the Step Functions handover is attempted as.
//!
//! RULE: EventBridge makes a state-machine target's call acting as the role that target names
//! (`Target$RoleArn`: "the Amazon Resource Name (ARN) of the IAM role to be used for this
//! target when the rule is triggered"), so a delivery is made only where this service can
//! assume that role — the role's own trust policy has to admit `events.amazonaws.com` — and
//! the policies in force on it allow `states:StartExecution` on the target; a target installed
//! again under the same `Id` REPLACES the one that was there, so each publication is decided
//! by the role in force when it is made, and an execution that does start is started with the
//! matched event as its input and runs the state machine's definition to a terminal status.
//! Neither leg is a `PutTargets` refusal: the role is read when the rule is triggered, not when
//! the target is installed.
//!
//! Three crates have to agree for that to hold (EventBridge matches the entry and attempts the
//! handover, IAM holds the roles and their documents, Step Functions holds the executions that
//! did or did not start), so the suite lives here rather than in any one of them. Every
//! observation is one a client makes: what `PutTargets` and `PutEvents` answered, and what
//! `ListExecutions`/`DescribeExecution` report for the state machine.
//!
//! The rows differ along what the rule generalises over — the document the target's role
//! carries when the publication is made: a role trusting another service only, a role trusting
//! this service but allowed another call of the target's service, a role trusting this service
//! and allowed the target's own call, a role trusting this service beside another, and then the
//! untrusted role again and a trusting one after it, so the rule is read in BOTH directions
//! rather than once. Each row installs its role on the SAME target id of the same rule and
//! publishes its own marked event. The recorded case is TWO rows: the untrusted role, then the
//! trusted one.
//!
//! A row whose handover is barred asserts an ABSENCE, and the deliveries of the rows after it
//! are the barrier for that: the LAST row of the table is one that must execute, and the whole
//! listing is read once more at the end, so no absence here rests on a wait.
//!
//! The sibling suite [`crate::cloudfront_api_call_event_sfn_target_role_trust`] spans the trust
//! documents of several targets of one rule for ONE event; this suite owns what a target
//! re-pointed between publications does, and what the started execution carries.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::form_encode;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The channel the matched events are published on: a custom source of the caller's own, with
/// the detail type and the nested `detail` member its rule filters on.
const SOURCE: &str = "sim2real.cloudfront.workflow";
const DETAIL_TYPE: &str = "CloudFront Distribution Event (Simulated)";
const EVENT_NAME: &str = "CreateInvalidation";

/// The service principal EventBridge assumes a target's role as, and two that are not it.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const LAMBDA_PRINCIPAL: &str = "lambda.amazonaws.com";
const S3_PRINCIPAL: &str = "s3.amazonaws.com";

/// The call EventBridge makes on a state-machine target, and another call of the same service,
/// which is not it.
const START_EXECUTION: &str = "states:StartExecution";
const DESCRIBE_STATE_MACHINE: &str = "states:DescribeStateMachine";

/// The names this suite's resources are created under. One rule, one target id, one state
/// machine: what differs between the rows is the role that target names.
const RULE: &str = "cloudfront-workflow-rule";
const TARGET_ID: &str = "sfn-target";
const MACHINE: &str = "cloudfront-workflow-machine";
const EXECUTION_ROLE: &str = "cloudfront-workflow-states-role";

/// The state machine every row's event is delivered to: one `Pass` state, so what a row
/// asserts is that the execution STARTED and ran its definition out, rather than anything it
/// computed.
const PASS_DEFINITION: &str = r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}"#;

/// The status a `Pass`-only execution settles in, and the one it is in while it still runs.
const SUCCEEDED: &str = "SUCCEEDED";
const RUNNING: &str = "RUNNING";

/// How long an execution is waited for before a row fails, and how often the listing is looked
/// at again. Generous: no row measures the deadline, only whether the handover was made.
const EXECUTION_BUDGET: Duration = Duration::from_secs(30);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One row: the document the target's role carries for this publication, and whether the
/// matched event must have started an execution under it.
struct Row {
    case: &'static str,
    /// Names this row's role, and marks the event this row publishes.
    name: &'static str,
    /// The service principals this row's role trusts for the assume.
    trusts: &'static [&'static str],
    /// The action the policies in force on this row's role allow.
    allows: &'static str,
    /// Whether this row's publication must have started an execution.
    executes: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a role trusting another service only, allowed the target's own call",
            name: "untrusted",
            trusts: &[LAMBDA_PRINCIPAL],
            allows: START_EXECUTION,
            executes: false,
        },
        Row {
            case: "a role trusting this service, allowed another call of the target's service",
            name: "unallowed",
            trusts: &[EVENTS_PRINCIPAL],
            allows: DESCRIBE_STATE_MACHINE,
            executes: false,
        },
        Row {
            case: "a role trusting this service, allowed the target's own call",
            name: "trusted",
            trusts: &[EVENTS_PRINCIPAL],
            allows: START_EXECUTION,
            executes: true,
        },
        Row {
            case: "the target pointed back at a role trusting another service only",
            name: "untrusted-again",
            trusts: &[S3_PRINCIPAL],
            allows: START_EXECUTION,
            executes: false,
        },
        Row {
            case: "a role trusting this service beside another, allowed the target's own call",
            name: "trusted-beside",
            trusts: &[S3_PRINCIPAL, EVENTS_PRINCIPAL],
            allows: START_EXECUTION,
            executes: true,
        },
    ]
}

/// The emulator as it is ASSEMBLED, on one engine: the handover EventBridge attempts is served
/// by the same Step Functions this suite reads the executions of, under the roles the same IAM
/// holds.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: every call carries a credential scope so
    // the router can name the service it belongs to.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One request to the service `signing_name` serves, as its status and body text.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> (u16, String) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One `X-Amz-Target` RPC call that must answer 200, as its parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> Value {
    let (status, text) = send(
        router,
        signing_name,
        &[
            (
                "content-type",
                format!("application/x-amz-json-{json_version}"),
            ),
            ("x-amz-target", target.to_string()),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {target} must answer 200, got {status} {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One EventBridge call (`awsJson1_1`) that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
    .await
}

/// One Step Functions call (`awsJson1_0`) that must answer 200.
async fn sfn(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "states",
        &format!("AWSStepFunctions.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// One `awsQuery` IAM action that must answer 200.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, parameters: &[(&str, &str)]) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in parameters {
        body.push('&');
        body.push_str(key);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, text) = send(
        router,
        "iam",
        &[(
            "content-type",
            "application/x-www-form-urlencoded".to_string(),
        )],
        body.into_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must answer 200, got {status} {text}"
    );
}

/// A trust policy admitting `principals` to the assume.
fn trust_policy(principals: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principals },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity policy allowing `action` on `resource`.
fn identity_policy(action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": action, "Resource": resource }],
    })
    .to_string()
}

/// This row's role, as the ARN it carries: created with the trust document the row names and
/// the one inline policy it is allowed on the target state machine.
async fn given_role(
    router: &MultiServiceRouter,
    row: &Row,
    machine: &str,
    account: &str,
) -> String {
    iam(
        router,
        row.case,
        "CreateRole",
        &[
            ("RoleName", row.name),
            ("AssumeRolePolicyDocument", &trust_policy(row.trusts)),
        ],
    )
    .await;
    iam(
        router,
        row.case,
        "PutRolePolicy",
        &[
            ("RoleName", row.name),
            ("PolicyName", "handover"),
            ("PolicyDocument", &identity_policy(row.allows, machine)),
        ],
    )
    .await;
    format!("arn:aws:iam::{account}:role/{}", row.name)
}

/// Every execution of `machine`, as the pair of the `detail.marker` its input carries and the
/// status it is in.
async fn executions(
    router: &MultiServiceRouter,
    case: &str,
    machine: &str,
) -> Vec<(String, String)> {
    let listed = sfn(
        router,
        case,
        "ListExecutions",
        &json!({ "stateMachineArn": machine }),
    )
    .await;
    let mut seen = Vec::new();
    let found = listed["executions"].as_array().cloned().unwrap_or_default();
    for execution in &found {
        let arn = execution["executionArn"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: a listed execution carries no ARN, got {execution}")
        });
        let described = sfn(
            router,
            case,
            "DescribeExecution",
            &json!({ "executionArn": arn }),
        )
        .await;
        let input: Value = described["input"]
            .as_str()
            .map(|text| serde_json::from_str(text).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let marker = input["detail"]["marker"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: an execution's input must carry the matched event, got \
                     {described}"
                )
            })
            .to_string();
        let status = described["status"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an execution carries no status, got {described}")
            })
            .to_string();
        seen.push((marker, status));
    }
    seen
}

/// The status the execution marked `marker` settles in, looked at again until it is terminal
/// or [`EXECUTION_BUDGET`] has passed; `None` while the machine holds no execution for it.
async fn settled_status(
    router: &MultiServiceRouter,
    case: &str,
    machine: &str,
    marker: &str,
) -> Option<String> {
    let deadline = Instant::now() + EXECUTION_BUDGET;
    loop {
        let found = executions(router, case, machine)
            .await
            .into_iter()
            .find(|(seen, _)| seen == marker);
        match found {
            Some((_, status)) if status != RUNNING => return Some(status),
            _ if Instant::now() >= deadline => return found.map(|(_, status)| status),
            _ => tokio::time::sleep(LOOK_AGAIN).await,
        }
    }
}

#[tokio::test]
async fn a_repointed_target_role_decides_each_state_machine_handover() {
    let router = emulator();
    let account = engine::emulator_account_id();
    let rows = rows();

    // The state machine every row's target names, under an execution role of its own.
    iam(
        &router,
        "setup",
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE),
            (
                "AssumeRolePolicyDocument",
                &trust_policy(&["states.amazonaws.com"]),
            ),
        ],
    )
    .await;
    let created = sfn(
        &router,
        "setup",
        "CreateStateMachine",
        &json!({
            "name": MACHINE,
            "definition": PASS_DEFINITION,
            "roleArn": format!("arn:aws:iam::{account}:role/{EXECUTION_ROLE}"),
        }),
    )
    .await;
    let machine = created["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateStateMachine reports no ARN, got {created}"))
        .to_string();

    // One rule on the DEFAULT bus, filtering on the nested detail member every row's event
    // carries, so what differs between the rows is the target's role alone.
    events(
        &router,
        "setup",
        "PutRule",
        &json!({
            "Name": RULE,
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [DETAIL_TYPE],
                "detail": { "eventName": [EVENT_NAME] },
            })
            .to_string(),
        }),
    )
    .await;

    for row in &rows {
        // This row's role, installed on the SAME target id: the one that was there is replaced.
        let role_arn = given_role(&router, row, &machine, account).await;
        let installed = events(
            &router,
            row.case,
            "PutTargets",
            &json!({
                "Rule": RULE,
                "Targets": [{ "Id": TARGET_ID, "Arn": &machine, "RoleArn": role_arn }],
            }),
        )
        .await;
        assert_eq!(
            installed["FailedEntryCount"],
            json!(0),
            "case {:?}: installing the target is not where the role is read, got {installed}",
            row.case
        );

        // This row's own event, marked so the execution it did or did not start is its own.
        let published = events(
            &router,
            row.case,
            "PutEvents",
            &json!({
                "Entries": [{
                    "Source": SOURCE,
                    "DetailType": DETAIL_TYPE,
                    "Detail": json!({ "eventName": EVENT_NAME, "marker": row.name }).to_string(),
                }],
            }),
        )
        .await;
        assert_eq!(
            published["FailedEntryCount"],
            json!(0),
            "case {:?}: the matching entry must be accepted, got {published}",
            row.case
        );

        if row.executes {
            let status = settled_status(&router, row.case, &machine, row.name).await;
            assert_eq!(
                status.as_deref(),
                Some(SUCCEEDED),
                "case {:?}: the matched event must start an execution carrying it, which runs the \
                 definition out",
                row.case
            );
        } else {
            // The handover is made inside the `PutEvents` that has already answered, so what
            // the machine holds now is settled; the rows after this one, and the sweep below,
            // read it again.
            let marked: Vec<(String, String)> = executions(&router, row.case, &machine)
                .await
                .into_iter()
                .filter(|(marker, _)| marker == row.name)
                .collect();
            assert!(
                marked.is_empty(),
                "case {:?}: a handover the target's role bars starts no execution, got {marked:?}",
                row.case
            );
        }
    }

    // The whole run, read once more at the end: the machine holds an execution for exactly the
    // rows whose role admitted the handover, each settled, and none for any other row.
    let mut settled: Vec<(String, String)> = executions(&router, "every row", &machine).await;
    settled.sort();
    let mut owed: Vec<(String, String)> = rows
        .iter()
        .filter(|row| row.executes)
        .map(|row| (row.name.to_string(), SUCCEEDED.to_string()))
        .collect();
    owed.sort();
    assert_eq!(
        settled, owed,
        "case \"every row\": expected the state machine to hold exactly {owed:?}, got {settled:?}"
    );
}
