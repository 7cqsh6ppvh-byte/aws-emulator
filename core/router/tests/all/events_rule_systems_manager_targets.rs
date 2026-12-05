// SPDX-License-Identifier: CC0-1.0

//! A rule's Systems Manager targets, driven end to end: EventBridge delivering a matched
//! event to the two kinds of Systems Manager resource a rule addresses, and that service's
//! own control plane reporting what the delivery asked it to do.
//!
//! The RULE pinned here: **a rule's target naming a Systems Manager COMMAND document is
//! delivered to by SENDING that command to the nodes the target's `RunCommandParameters`
//! describe ("to invoke a command on multiple EC2 instances with one rule, you can use the
//! RunCommandParameters field", `PutTargets`), and one naming an AUTOMATION DEFINITION is
//! delivered to by STARTING one execution of that runbook — each carrying what the TARGET
//! receives as the document's own parameters, so a target that reshapes the event is how a
//! client states them. A target naming any OTHER resource of that service addresses nothing a
//! rule runs, so no command is sent and no execution is started for it.**
//!
//! Source for the two calls: the Systems Manager model's own
//! (`smithy_query(query="operation",operation="SendCommand,StartAutomationExecution")` —
//! `SendCommand` takes `DocumentName`, `Targets` and `Parameters`, and
//! `StartAutomationExecution` takes `DocumentName` and `Parameters`), and `PutTargets`'
//! `RunCommandParameters$RunCommandTargets`, "the criteria (either InstanceIds or a tag) used
//! to specify which EC2 instances are to be sent the command". Every asserted member is read
//! back through Systems Manager's OWN reports — `ListCommands` for the command and
//! `GetAutomationExecution` for the execution — never from a second copy kept by this suite.
//!
//! Two crates have to agree for the rule to hold — EventBridge matches the envelope and makes
//! the call, and Systems Manager records what it was asked for — so the suite lives here
//! rather than in either of them.
//!
//! The targets of the one rule below span what the rule generalises over: the two Systems
//! Manager resource kinds a rule addresses, and a third resource of the SAME service that is
//! neither.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The account every generated emulator presents, whose resources the ARNs below name.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The rule every target below is attached to.
const RULE: &str = "on-order-shipped";

/// The event the rule matches.
const SOURCE: &str = "com.example.orders";
const DETAIL_TYPE: &str = "OrderShipped";

/// The command document the rule sends, and the runbook it starts.
const COMMAND_DOCUMENT: &str = "Fleet-Note";
const RUNBOOK: &str = "Fleet-Runbook";

/// The value each target states for its document's one parameter, through the `Input` it is
/// delivered with — which is what a client uses to state a document's parameters.
const NOTE: &str = "from-the-rule";

/// How long a poll loop looks for what a delivery asked for before failing the case.
///
/// Generous on purpose: the loop waits for the RECORD, looked for again until it is there,
/// and this deadline only bounds a call that was never made.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// Systems Manager and EventBridge over ONE engine, as `core/router/src/lib.rs` mounts them:
/// the delivery reaches Systems Manager through the in-process callback, and this suite reads
/// that service's own records back through its front door.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope,
    // which is where a service reads the Region from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host;x-amz-target, Signature=0000"
    )
}

/// One `awsJson1_1` call at `signing_name`'s endpoint, as its status and parsed body.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Systems Manager call, which must answer 200.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(router, "ssm", &format!("AmazonSSM.{operation}"), body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Systems Manager {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call, which must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(router, "events", &format!("AWSEvents.{operation}"), body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// The ARN of a Systems Manager resource of this account.
fn ssm_arn(resource: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:{resource}")
}

/// Create the command document the rule sends and the runbook it starts.
async fn given_documents(router: &MultiServiceRouter, case: &str) {
    // A command document whose one step writes the note it is given: the script's own input,
    // under the name the `aws:runShellScript` plugin documents it as.
    let command = json!({
        "schemaVersion": "2.2",
        "description": "Write the note the rule carried.",
        "parameters": {
            "note": {"type": "String", "description": "(Optional) The note.", "default": "unset"},
        },
        "mainSteps": [{
            "name": "runShell",
            "action": "aws:runShellScript",
            "inputs": {"runCommand": ["echo note={{ note }}"]},
        }],
    });
    ssm(
        router,
        case,
        "CreateDocument",
        &json!({
            "Name": COMMAND_DOCUMENT,
            "DocumentType": "Command",
            "DocumentFormat": "JSON",
            "Content": command.to_string(),
        }),
    )
    .await;
    // A runbook of one step that waits for no time at all: what this suite is about is that
    // the execution was STARTED with the parameters the target stated.
    let runbook = json!({
        "schemaVersion": "0.3",
        "description": "Note one value.",
        "parameters": {
            "Note": {"type": "String", "default": "unset"},
        },
        "mainSteps": [{
            "name": "wait",
            "action": "aws:sleep",
            "inputs": {"Duration": "PT0S"},
        }],
    });
    ssm(
        router,
        case,
        "CreateDocument",
        &json!({
            "Name": RUNBOOK,
            "DocumentType": "Automation",
            "DocumentFormat": "JSON",
            "Content": runbook.to_string(),
        }),
    )
    .await;
}

/// Install the rule and its three targets, and publish one event it matches.
async fn given_rule_and_event(router: &MultiServiceRouter, case: &str) {
    let pattern = json!({"source": [SOURCE], "detail-type": [DETAIL_TYPE]}).to_string();
    events(
        router,
        case,
        "PutRule",
        &json!({"Name": RULE, "State": "ENABLED", "EventPattern": pattern}),
    )
    .await;
    let put = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": RULE,
            "Targets": [
                {
                    "Id": "run-command",
                    "Arn": ssm_arn(&format!("document/{COMMAND_DOCUMENT}")),
                    "Input": json!({"note": [NOTE]}).to_string(),
                    "RunCommandParameters": {
                        "RunCommandTargets": [{"Key": "tag:Fleet", "Values": ["web"]}],
                    },
                },
                {
                    "Id": "runbook",
                    "Arn": ssm_arn(&format!("automation-definition/{RUNBOOK}")),
                    "Input": json!({"Note": [NOTE]}).to_string(),
                },
                {
                    // Another resource of the SAME service, which is neither kind a rule
                    // runs: nothing is sent and nothing is started for it.
                    "Id": "parameter",
                    "Arn": ssm_arn("parameter/dev/token"),
                },
            ],
        }),
    )
    .await;
    assert_eq!(
        put["FailedEntryCount"].as_i64(),
        Some(0),
        "case {case:?}: every target must be attached, got {put}"
    );
    let published = events(
        router,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({"order": "o-1"}).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        published["FailedEntryCount"].as_i64(),
        Some(0),
        "case {case:?}: the event must be published, got {published}"
    );
}

/// Poll `ListCommands` until the Region holds a command, and answer every command it holds.
async fn commands(router: &MultiServiceRouter, case: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = ssm(router, case, "ListCommands", &json!({})).await;
        let held = listed["Commands"].as_array().cloned().unwrap_or_default();
        if held.len() >= wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected at least {wanted} command(s) sent by the rule within \
             {POLL_DEADLINE:?}, got {listed}"
        );
        // Hand the runtime back, so anything the emulator is doing beside this task makes
        // progress between attempts rather than only when this one happens to block.
        ::tokio::task::yield_now().await;
    }
}

/// Poll `DescribeAutomationExecutions` until the Region holds an execution, and answer every
/// execution it holds.
async fn executions(router: &MultiServiceRouter, case: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = ssm(router, case, "DescribeAutomationExecutions", &json!({})).await;
        let held = listed["AutomationExecutionMetadataList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if held.len() >= wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected at least {wanted} execution(s) started by the rule \
             within {POLL_DEADLINE:?}, got {listed}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// RULE: the document target's delivery SENDS the command to the nodes it describes, the
/// runbook target's STARTS an execution of the runbook, and the third target runs nothing.
#[tokio::test]
async fn a_rules_systems_manager_targets_send_the_command_and_start_the_runbook() {
    let case = "the Systems Manager targets of one rule";
    let router = build_router();
    given_documents(&router, case).await;
    given_rule_and_event(&router, case).await;

    // The COMMAND the document target sent, read back through Systems Manager's own history.
    let sent = commands(&router, case, 1).await;
    assert_eq!(
        sent.len(),
        1,
        "case {case:?}: exactly one of the three targets sends a command, got {sent:?}"
    );
    let command = &sent[0];
    assert_eq!(
        command["DocumentName"].as_str(),
        Some(ssm_arn(&format!("document/{COMMAND_DOCUMENT}")).as_str()),
        "case {case:?}: expected the command to name the document the target's ARN does, \
         got {command}"
    );
    assert_eq!(
        command["Targets"],
        json!([{"Key": "tag:Fleet", "Values": ["web"]}]),
        "case {case:?}: expected the criteria the target's RunCommandParameters described, \
         got {command}"
    );
    assert_eq!(
        command["Parameters"]["note"],
        json!([NOTE]),
        "case {case:?}: expected the parameter value the target was delivered, got {command}"
    );
    assert!(
        command["Comment"]
            .as_str()
            .is_some_and(|comment| comment.contains(RULE)),
        "case {case:?}: expected the comment to name the rule that sent the command, got \
         {command}"
    );

    // The EXECUTION the runbook target started, read back the same way.
    let started = executions(&router, case, 1).await;
    assert_eq!(
        started.len(),
        1,
        "case {case:?}: exactly one of the three targets starts an execution, got {started:?}"
    );
    let metadata = &started[0];
    assert_eq!(
        metadata["DocumentName"].as_str(),
        Some(RUNBOOK),
        "case {case:?}: expected an execution of the runbook the target named, got {metadata}"
    );
    let execution_id = metadata["AutomationExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the execution must carry an id: {metadata}"));
    let read = ssm(
        &router,
        case,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": execution_id}),
    )
    .await;
    assert_eq!(
        read["AutomationExecution"]["Parameters"]["Note"],
        json!([NOTE]),
        "case {case:?}: expected the runbook to run with the parameter value the target was \
         delivered, got {read}"
    );
}
