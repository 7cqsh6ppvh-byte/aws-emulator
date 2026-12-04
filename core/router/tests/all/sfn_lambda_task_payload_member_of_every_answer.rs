// SPDX-License-Identifier: CC0-1.0

//! What the optimized Lambda invocation reports to the `Task` state that asked for it,
//! for every answer the invocation can come back with.
//!
//! RULE: the result of an `arn:aws:states:::lambda:invoke` task is the `Invoke` SDK
//! response, so the output member that operation binds its RESPONSE PAYLOAD to —
//! `Payload`, its `httpPayload`
//! (`smithy_query(query="operation",operation="Invoke",model_path="services/
//! service-com-amazonaws-lambda-awsgirapiservice/smithy-model/
//! com-amazonaws-lambda-awsgirapiservice.json")`) — is a member of that result for every
//! answer the call returns, holding the document the answer's body carried and the NULL
//! document for an answer that carried no body at all; so a definition reading
//! `$.Payload` out of the result resolves it whichever invocation type the task asked
//! for, and `StatusCode` beside it is the status that answer really came back with
//! (`Invoke`'s `httpResponseCode`).
//!
//! Three crates have to agree for that to hold — Step Functions makes the invocation and
//! builds the task's result out of its answer, IAM holds the documents the call is judged
//! against, and Lambda serves the invocation and runs the handler — and the asynchronous
//! leg is only observable from a fourth, the queue the handler itself writes to, so the
//! suite lives here rather than in any one of them.
//!
//! The rows differ along what the rule generalises over: the `InvocationType` the task
//! asks for (the default one the parameters name nothing for, `RequestResponse`, `Event`,
//! `DryRun`), and so the status the answer carries (200, 202, 204) and whether it carries
//! a body at all — with the two bodiless answers reached for different reasons (an
//! invocation Lambda QUEUED, and one it only VALIDATED) and a third `Payload` of nothing
//! reached through a body that IS the null document (a handler that returns nothing).
//!
//! What the asynchronous row also pins is that the null `Payload` is not a run that never
//! happened: the handler writes the event it was handed into a queue of its own, which is
//! where a client observes an invocation nothing waited for.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The reader of one element of an awsQuery answer, the percent-encoder for an
// `application/x-www-form-urlencoded` component and the poll that reads a stack's status:
// the `all` target is one crate root, so this suite borrows all three rather than
// carrying a second copy of each.
use crate::cloudformation_firehose_stream_stabilisation::stack_status;
use crate::query_wire::{form_encode, opt_element};

/// The Region every request here is signed for, and so the Region the function, the
/// queues and the state machines belong to. The stack poll this suite borrows reads that
/// Region, so both halves speak for one deployment.
const REGION: &str = "us-east-1";

/// The terminal status every row's execution must reach, and the one it sits in while its
/// task is still outstanding (`smithy_query(query="shape",shape="ExecutionStatus")`).
const SUCCEEDED: &str = "SUCCEEDED";
const RUNNING: &str = "RUNNING";

/// The `State` a function reports once it can be invoked (`FunctionConfiguration$State`:
/// "Active" once "the function is ready to be invoked").
const FUNCTION_ACTIVE: &str = "Active";

/// The `StackStatus` the function's stack must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The stack the function is deployed by, and the function's own name.
const FUNCTION_STACK: &str = "xsvc-sfn-invoke-payload-stack";
const FUNCTION_NAME: &str = "xsvc-sfn-invoke-payload-worker";

/// The optimized Lambda invocation the `Task` names: the integration whose result is the
/// `Invoke` SDK response, which is what this suite reads `Payload` and `StatusCode` out
/// of.
const INVOKE_RESOURCE: &str = "arn:aws:states:::lambda:invoke";

/// How long one invocation is given, as the function's own `Timeout`: generous, because
/// what is under test is the result the task came to and not how fast a host gets through
/// it.
const FUNCTION_TIMEOUT: u64 = 120;

/// How often to look while waiting for work another service's clock owes — a stack
/// reaching [`CREATE_COMPLETE`], a function reaching [`FUNCTION_ACTIVE`], an execution
/// leaving [`RUNNING`], a queued invocation's own message arriving — and how many looks
/// to take. The spans are those services' own, so no fixed sleep names the instant one
/// ends.
///
/// The deadline is generous because the host this suite runs on may be working through
/// the rest of the workspace's tests at the same time; nothing here waits it out, so a
/// run whose conditions hold promptly takes seconds.
const LOOK: Duration = Duration::from_millis(50);
const LOOKS: usize = 6_000;

/// The handler every row invokes: it writes the event it was handed into the queue that
/// event names — the only way a client observes an invocation nothing waited for — and
/// then either returns a document computed from that event or returns NOTHING, as the
/// event itself asks.
const WORKER_HANDLER: &str = r#"
import json

import boto3

QUEUES = boto3.client("sqs")


def handler(event, context):
    QUEUES.send_message(
        QueueUrl=event["queue"],
        MessageBody=json.dumps({"n": event["n"]}),
    )
    if event.get("quiet"):
        return None
    return {"ok": True, "n": event["n"]}
"#;

/// The emulator as it is ASSEMBLED, on one engine: every call below is served by the same
/// store, so the function the task invokes, the queue its handler writes to and the
/// execution a client reads are records of this one emulator.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One call to an AWS JSON service, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Step Functions call, requiring a 200.
async fn sfn(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "states", "AWSStepFunctions", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call, requiring a 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "sqs", "AmazonSQS", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SQS {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One awsQuery call of `service`, answered with its status and its XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One IAM call, requiring a 200.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, "iam", "2010-05-08", action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer 200 from IAM, got {status} with {body}"
    );
    body
}

/// One Lambda `restJson1` read, as its parsed body.
async fn lambda_get(router: &MultiServiceRouter, uri: &str) -> Value {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let body = response.body();
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).to_string()))
    }
}

/// A role `service` may assume, carrying `statements` as its inline policy; answers its
/// ARN.
async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    service: &str,
    statements: Value,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": service },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        case,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    let arn = opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole({name:?}) must answer an ARN"));
    let document = json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
    iam(
        router,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "inline"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    arn
}

/// Deploy the function every row invokes and answer its ARN, once Lambda reports it
/// [`FUNCTION_ACTIVE`].
///
/// The handler is declared as a stack's inline source, which CloudFormation archives into
/// the deployment package — the way a function whose handler is written out in a suite
/// comes to exist at all.
async fn given_function(router: &MultiServiceRouter, case: &str, role_arn: &str) -> String {
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Worker": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION_NAME,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": role_arn,
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": { "ZipFile": WORKER_HANDLER },
                },
            },
        },
    })
    .to_string();
    let (status, answered) = query(
        router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[("StackName", FUNCTION_STACK), ("TemplateBody", &template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack({FUNCTION_STACK:?}) must be accepted, got {status} with \
         {answered}"
    );
    let mut reported = stack_status(router, FUNCTION_STACK).await;
    for _ in 0..LOOKS {
        if reported.0 == CREATE_COMPLETE {
            break;
        }
        tokio::time::sleep(LOOK).await;
        reported = stack_status(router, FUNCTION_STACK).await;
    }
    assert_eq!(
        reported.0, CREATE_COMPLETE,
        "case {case:?}: the function's stack must reach {CREATE_COMPLETE}, last saw {}",
        reported.1
    );

    let mut configuration = Value::Null;
    for _ in 0..LOOKS {
        let uri = format!("/2015-03-31/functions/{FUNCTION_NAME}/configuration");
        configuration = lambda_get(router, &uri).await;
        if configuration["State"].as_str() == Some(FUNCTION_ACTIVE) {
            let arn = configuration["FunctionArn"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: the function must report its ARN, got {configuration}")
            });
            return arn.to_string();
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: the function must reach {FUNCTION_ACTIVE}, last saw {configuration}");
}

/// Create a state machine over `definition` and answer its ARN.
async fn given_machine(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    definition: &Value,
    role_arn: &str,
) -> String {
    let created = sfn(
        router,
        case,
        "CreateStateMachine",
        &json!({
            "name": name,
            "definition": definition.to_string(),
            "roleArn": role_arn,
        }),
    )
    .await;
    created["stateMachineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateStateMachine must answer an ARN"))
        .to_string()
}

/// Start one execution carrying `input` and answer the `DescribeExecution` that settled
/// it, looked at again until it has left [`RUNNING`].
async fn ran(
    router: &MultiServiceRouter,
    case: &str,
    machine_arn: &str,
    name: &str,
    input: &Value,
) -> Value {
    let started = sfn(
        router,
        case,
        "StartExecution",
        &json!({
            "stateMachineArn": machine_arn,
            "name": name,
            "input": input.to_string(),
        }),
    )
    .await;
    let execution_arn = started["executionArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: StartExecution must answer an ARN, got {started}")
        })
        .to_string();
    let mut reported = Value::Null;
    for _ in 0..LOOKS {
        reported = sfn(
            router,
            case,
            "DescribeExecution",
            &json!({ "executionArn": execution_arn }),
        )
        .await;
        if reported["status"].as_str() != Some(RUNNING) {
            return reported;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: the execution must leave {RUNNING}, last saw {reported}");
}

/// The JSON document a member of a response carries as text — an execution's `output`.
fn document(carrier: &Value, member: &str, case: &str) -> Value {
    let text = carrier[member].as_str().unwrap_or_else(|| {
        panic!("case {case:?}: expected a {member} carrying a JSON document, got {carrier}")
    });
    serde_json::from_str(text).unwrap_or_else(|why| {
        panic!("case {case:?}: the {member} must be a JSON document, got {text:?} ({why})")
    })
}

/// The first message waiting on `url`, parsed, looked for again until one arrives.
async fn delivered(router: &MultiServiceRouter, case: &str, url: &str) -> Value {
    for _ in 0..LOOKS {
        let received = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        if let Some(body) = received["Messages"]
            .as_array()
            .and_then(|messages| messages.first())
            .and_then(|message| message["Body"].as_str())
        {
            return serde_json::from_str(body).unwrap_or(Value::String(body.to_string()));
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: the handler's own message must reach {url:?}");
}

/// The definition one row runs: ONE `Task` state making the optimized invocation with the
/// row's `InvocationType`, whose `ResultSelector` reads the two members of the `Invoke`
/// response this rule is about out of the result.
fn definition(invocation_type: Option<&str>, function_arn: &str) -> Value {
    let mut parameters = json!({
        "FunctionName": function_arn,
        "Payload.$": "$",
    });
    if let Some(invocation_type) = invocation_type {
        parameters["InvocationType"] = json!(invocation_type);
    }
    json!({
        "StartAt": "Fire",
        "States": {
            "Fire": {
                "Type": "Task",
                "Resource": INVOKE_RESOURCE,
                "Parameters": parameters,
                "ResultSelector": {
                    "payload.$": "$.Payload",
                    "statusCode.$": "$.StatusCode",
                },
                "End": true,
            },
        },
    })
}

/// One row of the table: the invocation type the task asks for, what the handler is asked
/// to return, and the answer the task must report for it.
struct Row {
    case: &'static str,
    /// `Invoke`'s `InvocationType`, or `None` for parameters that name none — which is
    /// the operation's own default.
    invocation_type: Option<&'static str>,
    /// Whether the event asks the handler to return NOTHING.
    quiet: bool,
    /// The status that answer carries (`Invoke`'s `httpResponseCode`).
    status: i64,
    /// Whether the task's `Payload` is the document the handler RETURNED, which only an
    /// answer that carried a body of its own can report; every other row's `Payload` is
    /// the null document.
    reports_the_return: bool,
    /// Whether the invocation RUNS the handler, and so whether its message reaches the
    /// queue: a `DryRun` "validate[s] parameter values and verif[ies] that the user or
    /// role has permission to invoke the function" and runs nothing.
    runs: bool,
}

/// The catalog. The invocation types are the four the operation's own `InvocationType`
/// admits, counting the default no member names; the answers they come back with are the
/// 200 of a run that returned a document, the 200 of a run that returned nothing, the 202
/// of a queued invocation and the 204 of a validated one.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an asynchronous invocation, which is accepted with no payload at all",
            invocation_type: Some("Event"),
            quiet: false,
            status: 202,
            reports_the_return: false,
            runs: true,
        },
        Row {
            case: "a synchronous invocation whose handler returned a document",
            invocation_type: Some("RequestResponse"),
            quiet: false,
            status: 200,
            reports_the_return: true,
            runs: true,
        },
        Row {
            case: "a synchronous invocation whose handler returned nothing",
            invocation_type: Some("RequestResponse"),
            quiet: true,
            status: 200,
            reports_the_return: false,
            runs: true,
        },
        Row {
            case: "parameters naming no invocation type, which is the operation's default",
            invocation_type: None,
            quiet: false,
            status: 200,
            reports_the_return: true,
            runs: true,
        },
        Row {
            case: "a validated invocation, which runs nothing and carries no payload",
            invocation_type: Some("DryRun"),
            quiet: false,
            status: 204,
            reports_the_return: false,
            runs: false,
        },
    ]
}

/// RULE: the `Payload` member of the `Invoke` response is in an optimized Lambda task's
/// result for every answer the invocation returns — the document the answer's body
/// carried, and the null document for an answer that carried none — so a definition
/// reading `$.Payload` resolves it whichever invocation type the task asked for, and the
/// execution settles `SUCCEEDED`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_optimized_lambda_task_reports_the_payload_member_of_every_answer() {
    let setup = "the function and roles every row shares";
    let router = build_router();

    let function_role = given_role(
        &router,
        setup,
        "xsvc-sfn-invoke-payload-handler-role",
        "lambda.amazonaws.com",
        json!([{
            "Effect": "Allow",
            "Action": [
                "sqs:SendMessage",
                "logs:CreateLogGroup",
                "logs:CreateLogStream",
                "logs:PutLogEvents",
            ],
            "Resource": "*",
        }]),
    )
    .await;
    let function_arn = given_function(&router, setup, &function_role).await;
    let machine_role = given_role(
        &router,
        setup,
        "xsvc-sfn-invoke-payload-machine-role",
        "states.amazonaws.com",
        json!([{
            "Effect": "Allow",
            "Action": "lambda:InvokeFunction",
            "Resource": function_arn.clone(),
        }]),
    )
    .await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let marker = index as i64 + 1;
        let queue = sqs(
            &router,
            case,
            "CreateQueue",
            &json!({ "QueueName": format!("xsvc-sfn-invoke-payload-{index}") }),
        )
        .await;
        let queue_url = queue["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateQueue must answer a URL, got {queue}"))
            .to_string();

        let machine_arn = given_machine(
            &router,
            case,
            &format!("xsvc-sfn-invoke-payload-machine-{index}"),
            &definition(row.invocation_type, &function_arn),
            &machine_role,
        )
        .await;
        let reported = ran(
            &router,
            case,
            &machine_arn,
            "only",
            &json!({ "n": marker, "quiet": row.quiet, "queue": queue_url }),
        )
        .await;

        assert_eq!(
            reported["status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: the task's result must carry the Payload the definition reads, so \
             the execution must settle {SUCCEEDED}, got {reported}"
        );
        let output = document(&reported, "output", case);
        // What the handler returns is computed from the event this row handed it, so a
        // row whose answer reports that return expects the marker back inside it.
        let payload = match row.reports_the_return {
            true => json!({ "ok": true, "n": marker }),
            false => Value::Null,
        };
        assert_eq!(
            output.get("payload"),
            Some(&payload),
            "case {case:?}: expected the Payload {payload}, got {output}"
        );
        assert_eq!(
            output.get("statusCode"),
            Some(&json!(row.status)),
            "case {case:?}: expected the status {}, got {output}",
            row.status
        );

        // A null `Payload` is not a run that never happened: the handler writes the event
        // it was handed into the queue beside it, which is where a client observes an
        // invocation nothing waited for. An invocation that RAN nothing is not asserted
        // about here — the absence of a message is not something a reader can wait for.
        if row.runs {
            let message = delivered(&router, case, &queue_url).await;
            assert_eq!(
                message,
                json!({ "n": marker }),
                "case {case:?}: the invocation must have RUN the handler, which writes the \
                 event it was handed to its queue, got {message}"
            );
        }
    }
}
