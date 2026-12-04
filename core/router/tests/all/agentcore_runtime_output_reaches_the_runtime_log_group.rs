// SPDX-License-Identifier: CC0-1.0

//! What a deployed agent WROTE is readable from the log group its runtime endpoint vends.
//!
//! The rule under test: **an invocation of an agent runtime delivers whatever the deployed code
//! wrote to its standard streams into the CloudWatch Logs group that runtime endpoint vends —
//! one log event per LINE, in the order the code wrote them, in a stream named for the session
//! the invocation ran under — and it does so whatever the run came to, so the lines a failing
//! agent wrote are there too.** The invocation's answer and the runtime's logs are the only
//! evidence a deployed agent ran at all: an operator debugging one reads that group, so a group
//! that stays empty while the agent printed means the emulator reports an invocation as served
//! and leaves nothing to show it happened.
//!
//! The grounds are the vended destination the control plane already publishes: the group
//! `/aws/bedrock-agentcore/runtimes/<agentRuntimeId>-<endpointName>` exists from the runtime's
//! create, with no retention policy on it, and nothing in either plane's output names it — a
//! client derives it from the `agentRuntimeId` the create answered and then tails it. So what
//! the agent writes has to arrive THERE, under the session that wrote it, for any of that to be
//! readable.
//!
//! Five crates have to agree for one row to hold, which is why this suite lives here: Amazon S3
//! holds the code artifact, IAM holds the execution role, the AgentCore control plane owns the
//! runtime and vends its log group, the AgentCore data plane serves the invocation and delivers
//! what the code wrote, and CloudWatch Logs holds the group, the stream and the events.
//!
//! The rows differ along what the rule generalises over: how many lines the code writes and in
//! which call (one `print`, several in order, a write straight to the standard stream, a write
//! to the error stream), and what the run came to (an answer, and a raise after the line was
//! already written). Every row carries a marker of its own and asserts the events are what the
//! code made of THAT marker, so no line this emulator composed could pass a row. Two tests
//! beside them pin the rest of the rule: a READ of the agent's own card is a delivery to the
//! same code in a session, so what it writes lands in the same group and stream; and an
//! invocation whose code writes NOTHING leaves the group with no stream and no event, so a
//! stream is evidence of a write rather than of a call.
//!
//! Every clock-owed move — a log line arriving in the group — is POLLED for until it holds,
//! never slept for, and the deadline is generous: a row asserts that the delivery HAPPENS, not
//! how fast this host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery percent-encoder and the XML reader every awsQuery suite in this crate shares.
use crate::query_wire::{form_encode, opt_element};
// The `@httpLabel` percent-encoder the AgentCore data-plane suites share.
use crate::bedrock_agentcore_data_plane_parent_resources::label;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`): the route
/// decides which of the two serves a request.
const AGENTCORE: &str = "bedrock-agentcore";

/// The `X-Amz-Target` prefix the CloudWatch Logs model names an operation under.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The service principal an execution role of an agent runtime has to admit.
const AGENTCORE_PRINCIPAL: &str = "bedrock-agentcore.amazonaws.com";

/// The bucket every code artifact of this suite is stored in.
const CODE_BUCKET: &str = "agentcore-runtime-log-code";

/// The `AgentManagedRuntimeType` the deployed code is run under (source: smithy_query
/// query="shape" shape="AgentManagedRuntimeType", values PYTHON_3_10 | PYTHON_3_11 |
/// PYTHON_3_12 | PYTHON_3_13 | PYTHON_3_14 | NODE_22).
const PYTHON_RUNTIME: &str = "PYTHON_3_13";

/// The endpoint a runtime's create establishes, which is the one an invocation that names no
/// qualifier is addressed to — and whose group its logs are vended into.
const DEFAULT_ENDPOINT: &str = "DEFAULT";

/// The prefix CloudWatch Logs holds an AgentCore runtime's vended logs under, stated here as a
/// client derives it rather than read off the service that vends it.
const RUNTIME_LOG_GROUP_PREFIX: &str = "/aws/bedrock-agentcore/runtimes/";

/// The marker the name of a runtime's log stream carries, which is how a reader finds the
/// stream holding one session's runtime logs.
const RUNTIME_LOGS_MARKER: &str = "runtime-logs";

/// How long a delivery is waited for before a row gives up, and how often it looks again.
/// Generous on purpose: the deadline is here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);

/// The emulator with the five services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=00000000000000000000000000000000000000\
         00000000000000000000000000"
    )
}

/// One request against Amazon S3's REST surface, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/octet-stream")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// `PUT /<bucket>` — S3's `CreateBucket`, which holds every artifact of this suite.
async fn create_bucket(router: &MultiServiceRouter, case: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{CODE_BUCKET}"), "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateBucket({CODE_BUCKET:?}) must succeed, got {status} with {answered}"
    );
}

/// `PUT /<bucket>/<key>` — S3's `PutObject`, which puts the agent's code where its artifact
/// names it.
async fn put_object(router: &MultiServiceRouter, case: &str, key: &str, body: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{CODE_BUCKET}/{key}"), body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutObject({key:?}) must succeed, got {status} with {answered}"
    );
}

/// Create one IAM role the control plane can resolve, and answer its ARN.
async fn create_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": AGENTCORE_PRINCIPAL},
            "Action": "sts:AssumeRole"
        }]
    })
    .to_string();
    let mut body = "Action=CreateRole&Version=2010-05-08".to_string();
    for (key, value) in [
        ("RoleName", name),
        ("AssumeRolePolicyDocument", policy.as_str()),
    ] {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("iam.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let created = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole({name:?}) must succeed, got {status} with {created}"
    );
    opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole answered no ARN: {created}"))
}

/// `PUT /runtimes/` — the control plane's `CreateAgentRuntime`, deployed from the code artifact
/// stored at `prefix`. Answers the `agentRuntimeArn` and the `agentRuntimeId` it minted.
async fn create_runtime(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    prefix: &str,
) -> (String, String) {
    let payload = json!({
        "agentRuntimeName": name,
        "roleArn": role_arn,
        "agentRuntimeArtifact": {
            "codeConfiguration": {
                "code": {"s3": {"bucket": CODE_BUCKET, "prefix": prefix}},
                "runtime": PYTHON_RUNTIME,
                "entryPoint": ["main.py"],
            }
        },
        "networkConfiguration": {"networkMode": "PUBLIC"},
        "protocolConfiguration": {"serverProtocol": "HTTP"}
    })
    .to_string();
    let request = http::Request::builder()
        .method("PUT")
        .uri("/runtimes/")
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/json")
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let created: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 202,
        "case {case:?}: CreateAgentRuntime({name:?}) must be accepted, got {status} with \
         {created}"
    );
    let arn = created["agentRuntimeArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateAgentRuntime answered no ARN: {created}"))
        .to_string();
    let id = created["agentRuntimeId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateAgentRuntime answered no id: {created}"))
        .to_string();
    (arn, id)
}

/// `POST /runtimes/{agentRuntimeArn}/invocations` — `InvokeAgentRuntime`, with the payload as
/// the request body and the session the invocation runs under in the header the model binds it
/// to. Answers the status and the body.
async fn invoke(
    router: &MultiServiceRouter,
    agent_runtime_arn: &str,
    session: &str,
    payload: &str,
) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("/runtimes/{}/invocations", label(agent_runtime_arn)))
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("x-amzn-bedrock-agentcore-runtime-session-id", session)
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::from(payload.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        response.into_body().to_vec(),
    )
}

/// Call one CloudWatch Logs operation, answered with its status and parsed body.
async fn logs(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("logs"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// Call one CloudWatch Logs operation that must succeed, and answer its payload.
async fn logs_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, payload) = logs(router, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from logs {operation}, got {status} with {payload}"
    );
    payload
}

/// The log group a client derives for the DEFAULT endpoint of the runtime `agent_runtime_id`,
/// which is where that endpoint's invocations are logged.
fn runtime_log_group(agent_runtime_id: &str) -> String {
    format!("{RUNTIME_LOG_GROUP_PREFIX}{agent_runtime_id}-{DEFAULT_ENDPOINT}")
}

/// The events of `log_group` whose message carries `marker`, read the way a client tails a
/// runtime: `FilterLogEvents` with the marker as the pattern's one term.
async fn filtered(
    router: &MultiServiceRouter,
    case: &str,
    log_group: &str,
    marker: &str,
) -> Vec<Value> {
    let answered = logs_ok(
        router,
        case,
        "FilterLogEvents",
        &json!({"logGroupName": log_group, "filterPattern": format!("\"{marker}\"")}),
    )
    .await;
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Look again until `log_group` carries `expected` events matching `marker`, or the deadline
/// passes; answer whatever it carries then.
async fn delivered(
    router: &MultiServiceRouter,
    case: &str,
    log_group: &str,
    marker: &str,
    expected: usize,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let events = filtered(router, case, log_group, marker).await;
        if events.len() >= expected || Instant::now() >= giving_up_at {
            return events;
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// An agent that writes `writes` to its output before it answers, and answers what it made of
/// the request's payload.
///
/// `writes` is the body of the entry point, written in the deployment's own Python: the rows
/// differ in which call the deployed code reports through.
fn agent_writing(writes: &str, raising: bool) -> String {
    let answer = if raising {
        "raise RuntimeError(\"the agent gave up after it reported\")"
    } else {
        "return {\"echo\": payload[\"marker\"]}"
    };
    format!(
        r#"
import sys

from bedrock_agentcore.runtime import BedrockAgentCoreApp

app = BedrockAgentCoreApp()


@app.entrypoint
def invoke(payload):
    marker = payload["marker"]
{writes}
    {answer}


app.run()
"#
    )
}

/// ONE row: what the deployed code writes, what the invocation comes to, and the lines the
/// runtime's log group has to carry for it.
struct Row {
    case: &'static str,
    /// The runtime this row deploys, which names its role, its artifact's key and its runtime.
    name: &'static str,
    /// The marker this row's request carries, which every line it expects is made of.
    marker: &'static str,
    /// The session this row's invocation runs under (`SessionType`, 33..256).
    session: &'static str,
    /// The body of the entry point: what the deployed code writes, in its own Python.
    writes: &'static str,
    /// Whether the code RAISES after it has written, rather than answering.
    raising: bool,
    /// The messages the group has to carry for this row, in order — each a line the code
    /// wrote, with the marker in it.
    expected: &'static [&'static str],
}

/// RULE: whatever the deployed code writes to its standard streams becomes log events of the
/// group its runtime endpoint vends — one event per line, in the order written, in a stream
/// named for the session — whatever the run came to.
///
/// The rows differ in how many lines the code writes and through which call, and in whether the
/// run answered or raised after writing.
#[tokio::test]
async fn an_invocations_output_reaches_the_runtimes_log_group() {
    let router = build_router();
    create_bucket(&router, "the shared code bucket").await;

    let rows: &[Row] = &[
        Row {
            case: "one line printed before the answer",
            name: "printingAgent",
            marker: "printed-marker",
            session: "printing-agent-session-0000000001",
            writes: "    print(\"SIM2REAL-MARK \" + marker)",
            raising: false,
            expected: &["SIM2REAL-MARK printed-marker"],
        },
        Row {
            case: "several lines, one printed and one written straight to each standard stream",
            name: "verboseAgent",
            marker: "verbose-marker",
            session: "verbose-agent-session-00000000001",
            writes: "    print(\"first \" + marker)\n    \
                     sys.stdout.write(\"second \" + marker + \"\\n\")\n    \
                     sys.stderr.write(\"third \" + marker + \"\\n\")",
            raising: false,
            expected: &[
                "first verbose-marker",
                "second verbose-marker",
                "third verbose-marker",
            ],
        },
        Row {
            case: "a line written by an agent that then raises instead of answering",
            name: "raisingAgent",
            marker: "raised-marker",
            session: "raising-agent-session-00000000001",
            writes: "    print(\"reported \" + marker)",
            raising: true,
            expected: &["reported raised-marker"],
        },
    ];

    for row in rows {
        let case = row.case;
        let role = create_role(&router, case, &format!("{}-role", row.name)).await;
        let key = format!("{}/main.py", row.name);
        put_object(&router, case, &key, &agent_writing(row.writes, row.raising)).await;
        let (runtime_arn, runtime_id) =
            create_runtime(&router, case, row.name, &role, &key).await;

        let (status, body) = invoke(
            &router,
            &runtime_arn,
            row.session,
            &json!({"marker": row.marker}).to_string(),
        )
        .await;
        let answered = String::from_utf8_lossy(&body).into_owned();
        if row.raising {
            // An agent that raised produced no answer, so the invocation is the modelled
            // dependency failure — and its lines still have to be readable.
            assert_eq!(
                status, 424,
                "case {case:?}: expected the modelled 424 for an agent that raised, got \
                 {status} with {answered:?}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from InvokeAgentRuntime, got {status} with \
                 {answered:?}"
            );
            let document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            assert_eq!(
                document["echo"].as_str(),
                Some(row.marker),
                "case {case:?}: expected the answer the deployed code made of {:?}, got \
                 {answered:?}",
                row.marker
            );
        }

        let log_group = runtime_log_group(&runtime_id);
        let events = delivered(&router, case, &log_group, row.marker, row.expected.len()).await;
        let messages: Vec<&str> = events
            .iter()
            .map(|event| event["message"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            messages,
            row.expected.to_vec(),
            "case {case:?}: expected {log_group} to carry the lines the deployed code wrote \
             ({:?}), got {messages:?}",
            row.expected
        );
        // Every one of them is in a stream named for the session the invocation ran under,
        // which is how a reader of the group tells one session's logs from another's.
        let marker_in_the_name = format!("[{RUNTIME_LOGS_MARKER}-{}]", row.session);
        for event in &events {
            let stream = event["logStreamName"].as_str().unwrap_or_default();
            assert!(
                stream.contains(&marker_in_the_name),
                "case {case:?}: expected the event's stream to name the session \
                 ({marker_in_the_name:?}), got {stream:?}"
            );
        }
        // The group is the one the runtime's create vended, with no retention policy on it: the
        // logs of a runtime never expire.
        let described = logs_ok(
            &router,
            case,
            "DescribeLogGroups",
            &json!({"logGroupNamePrefix": log_group}),
        )
        .await;
        let groups = described["logGroups"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            groups.len(),
            1,
            "case {case:?}: expected exactly the runtime's own group under {log_group:?}, got \
             {described}"
        );
        assert!(
            groups[0].get("retentionInDays").is_none(),
            "case {case:?}: expected no retention on the runtime's vended group, got \
             {described}"
        );
    }
}

/// RULE, over the other delivery to the deployed code: a READ of the agent's own card reaches
/// that code in a session too, so what the code writes serving it lands in the same group and
/// the same session's stream — which is what the read's own refusal points a client at.
#[tokio::test]
async fn a_card_reads_output_reaches_the_runtimes_log_group() {
    let case = "an agent that reports a line while serving its card";
    let router = build_router();
    create_bucket(&router, case).await;
    let role = create_role(&router, case, "cardReportingAgent-role").await;
    let key = "cardReportingAgent/main.py";
    let marker = "card-read-marker";
    put_object(&router, case, key, &agent_serving_a_card(marker)).await;
    let (runtime_arn, runtime_id) =
        create_runtime(&router, case, "cardReportingAgent", &role, key).await;

    let session = "card-reading-session-000000000001";
    let path = format!(
        "/runtimes/{}/invocations/.well-known/agent-card.json",
        label(&runtime_arn)
    );
    let request = http::Request::builder()
        .method("GET")
        .uri(path)
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header("x-amzn-bedrock-agentcore-runtime-session-id", session)
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = response.into_body().to_vec();
    let answered = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAgentCard, got {status} with {answered:?}"
    );

    let log_group = runtime_log_group(&runtime_id);
    let expected = format!("serving the card for {marker}");
    let events = delivered(&router, case, &log_group, marker, 1).await;
    let messages: Vec<&str> = events
        .iter()
        .map(|event| event["message"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        messages,
        vec![expected.as_str()],
        "case {case:?}: expected {log_group} to carry the line the deployed code wrote serving \
         the card ({expected:?}), got {messages:?}"
    );
    let marker_in_the_name = format!("[{RUNTIME_LOGS_MARKER}-{session}]");
    for event in &events {
        let stream = event["logStreamName"].as_str().unwrap_or_default();
        assert!(
            stream.contains(&marker_in_the_name),
            "case {case:?}: expected the event's stream to name the session \
             ({marker_in_the_name:?}), got {stream:?}"
        );
    }
}

/// An agent that serves its own A2A agent card at the card's route, and reports a line carrying
/// `marker` while it does.
fn agent_serving_a_card(marker: &str) -> String {
    format!(
        r#"
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        print("serving the card for {marker}")
        card = json.dumps(
            {{"protocolVersion": "0.3.0", "name": "{marker}", "skills": []}}
        ).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(card)))
        self.end_headers()
        self.wfile.write(card)

    def log_message(self, template, *held):
        return None


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#
    )
}

/// RULE, the other half: a stream in a runtime's log group is evidence of a WRITE, so an
/// invocation whose deployed code writes nothing leaves the group exactly as the create vended
/// it — no stream and no event — rather than an empty stream named for the session.
#[tokio::test]
async fn an_invocation_that_writes_nothing_leaves_the_group_as_the_create_vended_it() {
    let case = "an agent that answers without writing anything";
    let router = build_router();
    create_bucket(&router, case).await;
    let role = create_role(&router, case, "silentAgent-role").await;
    let key = "silentAgent/main.py";
    put_object(&router, case, key, &agent_writing("    pass", false)).await;
    let (runtime_arn, runtime_id) = create_runtime(&router, case, "silentAgent", &role, key).await;

    let session = "silent-agent-session-000000000001";
    let (status, body) = invoke(
        &router,
        &runtime_arn,
        session,
        &json!({"marker": "silent-marker"}).to_string(),
    )
    .await;
    let answered = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from InvokeAgentRuntime, got {status} with {answered:?}"
    );

    let log_group = runtime_log_group(&runtime_id);
    let streams = logs_ok(
        &router,
        case,
        "DescribeLogStreams",
        &json!({"logGroupName": log_group}),
    )
    .await;
    let held = streams["logStreams"].as_array().cloned().unwrap_or_default();
    assert!(
        held.is_empty(),
        "case {case:?}: expected {log_group} to hold no stream for an invocation that wrote \
         nothing, got {streams}"
    );
}
