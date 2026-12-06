// SPDX-License-Identifier: CC0-1.0

//! How a SWF Lambda task reports an invocation AWS Lambda REFUSED, over the three crates that
//! hold the answer: SWF owns the workflow execution and its history, Lambda answers for the
//! invocation, and IAM holds the role the execution attaches so the task is dispatched at all.
//!
//! RULE: when the Lambda invocation a `ScheduleLambdaFunction` task makes is refused rather
//! than run, the `LambdaFunctionFailed` event reports THAT ANSWER as the invoker states a
//! caught service exception — one line holding Lambda's own sentence followed by the clause
//! naming the call it came from (the service that answered, the HTTP status it answered with,
//! the error code it answered under, the identifier of that answer and the proxy it came
//! through) — with `reason` the same error code. Nothing of the invoker's internals belongs in
//! a history field: the message is stated once, and no type name, header map or raw body of
//! the answer appears in it.
//!
//! Only a cross-service suite can pin it: the history is SWF's and the refusal is Lambda's,
//! and neither crate on its own sees the other side of the hand-over.
//!
//! The rows span what the rule generalises over — the refusal CLASS a task's invocation comes
//! back with, and so the sentence, the status and the code the line carries: a function name
//! no function was created for in each of the forms a `FunctionName` may take (a bare name, a
//! qualified name, this Region's full ARN, another Region's full ARN), and a name in none of
//! those forms, which Lambda refuses as a parameter violation instead. No expected sentence,
//! status or code is written out here: each row's is read off a DIRECT invocation of the same
//! name, so what the history reports is held against what Lambda itself answers.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region the decider's own calls are signed for, which is the Region a task whose name
/// carries none is invoked in, and a DIFFERENT Region, for the row whose name carries one.
const REGION: &str = "us-east-1";
const OTHER_REGION: &str = "eu-west-1";

/// An access key id no record is held for: it resolves to the account's own identity, which no
/// identity-based document bounds, so the fixtures and the calls are made with it.
const ACCOUNT_KEY: &str = "EMULATORSETUPKEY0001";

/// Where Lambda binds the function collection and one invocation.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The `X-Amz-Target` prefix of SWF's `awsJson1_0` wire protocol.
const SWF_TARGET_PREFIX: &str = "SimpleWorkflowService";

/// The domain and workflow type every run of this suite belongs to, and the prefix of the
/// decider task list ONE run waits in: a run of its own task list is a run whose decision
/// tasks no other row's poll can be handed.
const DOMAIN: &str = "swf-lam-refusal-domain";
const WORKFLOW_TYPE: (&str, &str) = ("swf-lam-refusal-wf", "1.0");
const DECIDER_LIST: &str = "swf-lam-refusal-deciders";

/// The bare function name no `CreateFunction` was made for, which every row names in one form
/// or another.
///
/// Short enough that the FULL-ARN form of it still satisfies the modelled bound on the name a
/// decision may carry (`ScheduleLambdaFunctionDecisionAttributes$name` is a `FunctionName`,
/// length 1-64, `smithy_query(query="shape",shape="ScheduleLambdaFunctionDecisionAttributes")`),
/// since "the name, or ARN, of the Lambda function to schedule" is the one member both forms go
/// in.
const ABSENT_FUNCTION: &str = "swf-no-such-fn";

/// The `startToCloseTimeout` every row's task carries: the LONGEST one SWF gives a Lambda task
/// ("any integer from 1-900"). Nothing here tests a task's own timeout, so it is given all the
/// room there is — this target runs thousands of tests beside this one, and a refusal must not
/// turn into a timeout because the host was busy.
const TASK_START_TO_CLOSE: &str = "900";

/// How long this suite looks for the terminal event the invocation records, and how often. The
/// invocation is made off the response path, so looking again is what replaces a guessed wait;
/// the deadline only bounds a hang.
const WAIT: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(25);

/// The event a refused invocation records, and the attributes member it is carried in.
const FAILED: &str = "LambdaFunctionFailed";
const FAILED_ATTRIBUTES: &str = "lambdaFunctionFailedEventAttributes";

/// The events that say the task is no longer in flight, so the history has settled.
const TERMINAL: [&str; 4] = [
    "LambdaFunctionCompleted",
    FAILED,
    "LambdaFunctionTimedOut",
    "StartLambdaFunctionFailed",
];

/// The fixed text of the clause the invoker states a caught service exception's call in, and
/// the service AWS Lambda is named by in it.
const CLAUSE_OPEN: &str = " (Service: AWSLambda; Status Code: ";
const CLAUSE_CODE: &str = "; Error Code: ";
const CLAUSE_REQUEST_ID: &str = "; Request ID: ";
const CLAUSE_CLOSE: &str = "; Proxy: null)";

/// Fragments no history field may carry: the invoker's own rendering of a failed call, whose
/// type names, header map and raw response body are what a dump of it leaks into the history.
const INTERNALS: [&str; 6] = [
    "ServiceError",
    "SdkBody",
    "SdkError",
    "ErrorMetadata",
    "StatusCode(",
    "service error:",
];

/// One row: a `FunctionName` Lambda will refuse, and the Region the invocation it is refused
/// in is addressed to.
struct Row {
    case: &'static str,
    /// The name the decision carries, built from the account the emulator mints ARNs for.
    name: String,
    /// The Region the invocation is addressed to, which a name carrying no Region leaves as
    /// the decider's own.
    region: String,
}

/// The rows, over the account id the emulator's ARNs carry.
fn rows(account: &str) -> Vec<Row> {
    vec![
        Row {
            case: "a bare name no function was created for",
            name: ABSENT_FUNCTION.to_string(),
            region: REGION.to_string(),
        },
        Row {
            case: "a qualified name no function was created for",
            name: format!("{ABSENT_FUNCTION}:7"),
            region: REGION.to_string(),
        },
        Row {
            case: "this Region's full ARN, of no function",
            name: function_arn(REGION, account, ABSENT_FUNCTION),
            region: REGION.to_string(),
        },
        Row {
            case: "another Region's full ARN, of no function",
            name: function_arn(OTHER_REGION, account, ABSENT_FUNCTION),
            region: OTHER_REGION.to_string(),
        },
        Row {
            case: "a name in none of the documented function-name forms",
            name: format!("{ABSENT_FUNCTION}:7:9"),
            region: REGION.to_string(),
        },
    ]
}

/// A Lambda function ARN, the one `FunctionName` form that names a Region.
fn function_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:lambda:{region}:{account}:function:{name}")
}

/// The emulator as it is ASSEMBLED, on one engine: SWF, Lambda and IAM all reach the same
/// store.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` in `region`: the pair that
/// routes the request, names the principal it speaks for and says which Region's resources it
/// addresses.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One awsQuery call that must be served, as its XML body.
async fn query(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{signing_name}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name, REGION))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer 200 from {signing_name}, got {status} with {text}"
    );
    text
}

/// What one Lambda invocation answered: the facts the line a refusal is reported in states.
struct Refusal {
    status: u16,
    code: String,
    message: String,
}

/// Invoke `name` in `region` DIRECTLY and report the refusal Lambda answered with.
///
/// This is the control every row is judged against: what the history reports must be what
/// Lambda itself answers for the same name, rather than anything worded in this suite.
async fn refusal_of(router: &MultiServiceRouter, case: &str, name: &str, region: &str) -> Refusal {
    let host = format!("lambda.{region}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}{FUNCTIONS_URI}/{name}/invocations"))
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda", region))
        .body(Bytes::from(Vec::new()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    let text = String::from_utf8_lossy(&body).into_owned();
    let code = parts
        .headers
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split([':', '#']).next_back().unwrap_or(value).to_string())
        .unwrap_or_default();
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let message = parsed["Message"]
        .as_str()
        .or_else(|| parsed["message"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        status >= 400 && !code.is_empty() && !message.is_empty(),
        "case {case:?}: Lambda must refuse an invocation of {name:?} with a code and a \
         sentence, got {status} with {text}"
    );
    Refusal {
        status,
        code,
        message,
    }
}

/// One SWF `awsJson1_0` call that must be served, as its parsed body.
async fn swf(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let host = format!("swf.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{SWF_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("swf", REGION))
        .body(Bytes::from(body.to_string().into_bytes()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// Create the IAM role `name` trusted by `service` and allowed to invoke any function, and
/// answer its ARN: the wiring a workflow execution's `lambdaRole` carries so SWF has a role to
/// assume for the invocation.
async fn given_lambda_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "swf.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = query(
        router,
        case,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "lambda:InvokeFunction",
            "Resource": "*",
        }],
    })
    .to_string();
    query(
        router,
        case,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "invoke-lambda"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// The account id an ARN this emulator minted carries, read off that ARN's fifth field.
fn account_of(arn: &str) -> String {
    arn.split(':').nth(4).unwrap_or_default().to_string()
}

/// The `eventType` of one history event.
fn event_type(event: &Value) -> &str {
    event["eventType"].as_str().unwrap_or_default()
}

/// The run's history, looked at until the Lambda task has left the scheduled state or a
/// generous deadline passes. The invocation is made off the response path, so looking again is
/// what replaces a guessed wait.
async fn settled(
    router: &MultiServiceRouter,
    case: &str,
    workflow_id: &str,
    run_id: &str,
) -> Vec<Value> {
    let looks = u32::try_from(WAIT.as_millis() / LOOK.as_millis().max(1)).unwrap_or(u32::MAX);
    let mut events = Vec::new();
    for _ in 0..looks {
        events = swf(
            router,
            case,
            "GetWorkflowExecutionHistory",
            &json!({
                "domain": DOMAIN,
                "execution": { "workflowId": workflow_id, "runId": run_id },
            }),
        )
        .await["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if events
            .iter()
            .any(|event| TERMINAL.contains(&event_type(event)))
        {
            return events;
        }
        tokio::time::sleep(LOOK).await;
    }
    let types: Vec<&str> = events.iter().map(event_type).collect();
    panic!("case {case:?}: the Lambda task must reach one of {TERMINAL:?}, last saw {types:?}");
}

/// A refused Lambda task's `details` is the one line the invoker states for the answer Lambda
/// gave, and its `reason` is the code that answer carried.
#[tokio::test]
async fn a_refused_lambda_task_reports_the_answer_lambda_gave() {
    let router = build_router();
    let setup = "setup";
    let role = given_lambda_role(&router, setup, "swf-lam-refusal-invoke").await;
    let account = account_of(&role);
    assert_eq!(
        account.len(),
        12,
        "case {setup:?}: the role's ARN must name the account, got {role:?}"
    );
    swf(&router, setup, "RegisterDomain", &json!({
        "name": DOMAIN,
        "workflowExecutionRetentionPeriodInDays": "1",
    }))
    .await;
    swf(
        &router,
        setup,
        "RegisterWorkflowType",
        &json!({
            "domain": DOMAIN,
            "name": WORKFLOW_TYPE.0,
            "version": WORKFLOW_TYPE.1,
            "defaultTaskList": { "name": format!("{DECIDER_LIST}-default") },
            "defaultTaskStartToCloseTimeout": "60",
            "defaultExecutionStartToCloseTimeout": "600",
            "defaultChildPolicy": "TERMINATE",
        }),
    )
    .await;

    for (index, row) in rows(&account).into_iter().enumerate() {
        let case = row.case;
        // The control: what Lambda itself answers for this row's name, in the Region the task's
        // invocation is addressed to.
        let refused = refusal_of(&router, case, &row.name, &row.region).await;

        let workflow_id = format!("swf-lam-refusal-run-{index}");
        let task_list = format!("{DECIDER_LIST}-{index}");
        let run_id = swf(
            &router,
            case,
            "StartWorkflowExecution",
            &json!({
                "domain": DOMAIN,
                "workflowId": workflow_id,
                "workflowType": { "name": WORKFLOW_TYPE.0, "version": WORKFLOW_TYPE.1 },
                "taskList": { "name": task_list },
                "lambdaRole": role,
            }),
        )
        .await["runId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !run_id.is_empty(),
            "case {case:?}: the execution must be started with a run id"
        );

        let task = swf(
            &router,
            case,
            "PollForDecisionTask",
            &json!({ "domain": DOMAIN, "taskList": { "name": task_list } }),
        )
        .await;
        let token = task["taskToken"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a decision task must be waiting"))
            .to_string();
        assert_eq!(
            task["workflowExecution"]["runId"].as_str().unwrap_or_default(),
            run_id,
            "case {case:?}: the decision task must belong to this run, got {task}"
        );
        swf(
            &router,
            case,
            "RespondDecisionTaskCompleted",
            &json!({
                "taskToken": token,
                "decisions": [{
                    "decisionType": "ScheduleLambdaFunction",
                    "scheduleLambdaFunctionDecisionAttributes": {
                        "id": format!("lam-{index}"),
                        "name": row.name,
                        "startToCloseTimeout": TASK_START_TO_CLOSE,
                    },
                }],
            }),
        )
        .await;

        let events = settled(&router, case, &workflow_id, &run_id).await;
        let terminal: Vec<&Value> = events
            .iter()
            .filter(|event| event_type(event) == FAILED)
            .collect();
        assert_eq!(
            terminal.len(),
            1,
            "case {case:?}: a refused invocation records exactly one {FAILED}, got {:?}",
            events.iter().map(event_type).collect::<Vec<_>>()
        );
        let attributes = &terminal[0][FAILED_ATTRIBUTES];
        assert_eq!(
            attributes["reason"].as_str().unwrap_or_default(),
            refused.code,
            "case {case:?}: the failure's reason is the code Lambda answered under, got {}",
            terminal[0]
        );

        let details = attributes["details"].as_str().unwrap_or_default();
        let head = format!(
            "{}{CLAUSE_OPEN}{}{CLAUSE_CODE}{}{CLAUSE_REQUEST_ID}",
            refused.message, refused.status, refused.code
        );
        assert!(
            details.starts_with(&head),
            "case {case:?}: expected the details to open {head:?}, got {details:?}"
        );
        assert!(
            details.ends_with(CLAUSE_CLOSE),
            "case {case:?}: expected the details to end {CLAUSE_CLOSE:?}, got {details:?}"
        );
        let request_id = details
            .strip_prefix(&head)
            .and_then(|rest| rest.strip_suffix(CLAUSE_CLOSE))
            .unwrap_or_default();
        assert!(
            !request_id.is_empty()
                && request_id
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '-'),
            "case {case:?}: expected the clause to name the answer's request id, got \
             {request_id:?} in {details:?}"
        );
        // The sentence is stated ONCE, and nothing of the invoker's own rendering of the
        // failed call reaches the history.
        assert_eq!(
            details.matches(refused.message.as_str()).count(),
            1,
            "case {case:?}: expected Lambda's sentence once, got {details:?}"
        );
        for internal in INTERNALS {
            assert!(
                !details.contains(internal),
                "case {case:?}: expected no invoker internals, got {internal:?} in {details:?}"
            );
        }
        assert_eq!(
            details.matches(CLAUSE_OPEN).count(),
            1,
            "case {case:?}: expected one clause naming the call, got {details:?}"
        );
    }
}
