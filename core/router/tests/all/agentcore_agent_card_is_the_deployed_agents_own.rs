// SPDX-License-Identifier: CC0-1.0

//! The A2A agent card `GetAgentCard` reports is the DEPLOYED AGENT's own document.
//!
//! The rule under test: **`GetAgentCard` reports the agent card the code deployed to the
//! addressed endpoint of an agent runtime serves at the route a card is read at, read in the
//! session the request names; an agent or alias that resolves to nothing is the modelled 404,
//! and a deployment that serves no card there is the modelled 424 — no card is composed by
//! this emulator.** Four crates have to agree for a row to hold (Amazon S3 holds the code
//! artifact, IAM holds the execution role, the AgentCore control plane owns the runtime, the
//! AgentCore data plane serves the read), so the suite lives here.
//!
//! The rows differ along what the read resolves to: an agent whose code serves a card at that
//! route, an agent whose code stands up no server for it, an alias that names no endpoint on
//! an agent that does exist, and an ARN no runtime was ever created under. The card the
//! serving agent writes carries a marker of its own and the request's own method, route and
//! session, so no document this emulator composed could pass the row — and the session the
//! read ran in is then read back by stopping it through `StopRuntimeSession`.
//!
//! Nothing here sleeps and nothing is asserted about the wall clock.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The `@httpLabel` percent-encoder the AgentCore data-plane suites share.
use crate::bedrock_agentcore_data_plane_parent_resources::label;
// The awsQuery percent-encoder and the XML reader every awsQuery suite in this crate shares.
use crate::query_wire::{form_encode, opt_element};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`): the route
/// decides which of the two serves a request.
const AGENTCORE: &str = "bedrock-agentcore";

/// The service principal an execution role of an agent runtime has to admit.
const AGENTCORE_PRINCIPAL: &str = "bedrock-agentcore.amazonaws.com";

/// The bucket every code artifact of this suite is stored in.
const CODE_BUCKET: &str = "agentcore-agent-card-code";

/// The `AgentManagedRuntimeType` the deployed code is run under (source: smithy_query
/// query="shape" shape="AgentManagedRuntimeType", values PYTHON_3_10 | PYTHON_3_11 |
/// PYTHON_3_12 | PYTHON_3_13 | PYTHON_3_14 | NODE_22).
const PYTHON_RUNTIME: &str = "PYTHON_3_13";

/// The session every read of this suite is addressed under: a `runtimeSessionId` of the length
/// that member admits (`SessionType`, 33..256).
const SESSION: &str = "agent-card-read-session-000000001";

/// The endpoint alias a call that names no `qualifier` addresses, which the control plane
/// establishes with every runtime.
const DEFAULT_QUALIFIER: &str = "DEFAULT";

/// The route a read of the card reaches the deployed code at, which this operation's own URI
/// mirrors (source: smithy_query query="operation" operation="GetAgentCard", `http.uri`:
/// `/runtimes/{agentRuntimeArn}/invocations/.well-known/agent-card.json`).
const CARD_ROUTE: &str = "/.well-known/agent-card.json";

/// The emulator with the four services this suite exercises, mounted on ONE engine exactly as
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
/// stored at `prefix`. Answers the ARN that service minted.
async fn create_runtime(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    prefix: &str,
) -> String {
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
        // An agent that serves an A2A agent card is an A2A server
        // (`smithy_query(query="shape",shape="ProtocolConfiguration")`, member
        // `serverProtocol`).
        "protocolConfiguration": {"serverProtocol": "A2A"}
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
        "case {case:?}: CreateAgentRuntime({name:?}) must be accepted, got {status} with {created}"
    );
    created["agentRuntimeArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateAgentRuntime answered no ARN: {created}"))
        .to_string()
}

/// What one call of the data plane answered.
#[derive(Debug)]
struct Answered {
    status: u16,
    /// The `X-Amzn-Bedrock-AgentCore-Runtime-Session-Id` header the answer carried.
    session: String,
    body: Vec<u8>,
}

impl Answered {
    /// The answer's payload as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The answer as the document it carries, or `Null`.
    fn document(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The error code a refused call carries, read off the `__type` its restJson1 error
    /// document names the shape in.
    fn error_code(&self) -> String {
        self.document()
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `message` a refused call carries.
    fn message(&self) -> String {
        self.document()
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One call of the AgentCore data plane, with the session in the header the model binds it to.
async fn data_plane(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    session: &str,
) -> Answered {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header("accept", "application/json")
        .header("x-amzn-bedrock-agentcore-runtime-session-id", session)
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered_session = response
        .headers()
        .get("x-amzn-bedrock-agentcore-runtime-session-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Answered {
        status,
        session: answered_session,
        body: response.into_body().to_vec(),
    }
}

/// `GET /runtimes/{agentRuntimeArn}/invocations/.well-known/agent-card.json` — `GetAgentCard`.
async fn get_agent_card(
    router: &MultiServiceRouter,
    agent_runtime_arn: &str,
    qualifier: Option<&str>,
) -> Answered {
    let mut path = format!(
        "/runtimes/{}/invocations/.well-known/agent-card.json",
        label(agent_runtime_arn)
    );
    if let Some(named) = qualifier {
        path.push_str("?qualifier=");
        path.push_str(&label(named));
    }
    data_plane(router, "GET", &path, SESSION).await
}

/// `POST /runtimes/{agentRuntimeArn}/stopruntimesession` — `StopRuntimeSession`, which is how
/// the session a card read ran in is read back.
async fn stop_runtime_session(
    router: &MultiServiceRouter,
    agent_runtime_arn: &str,
    session: &str,
) -> Answered {
    let path = format!(
        "/runtimes/{}/stopruntimesession",
        label(agent_runtime_arn)
    );
    data_plane(router, "POST", &path, session).await
}

/// The card the serving agent of this suite is deployed with: a document of its own, carrying
/// a marker no other row uses.
fn deployed_card() -> Value {
    json!({
        "protocolVersion": "0.3.0",
        "name": "deployed-card-marker",
        "description": "the card the deployed agent serves",
        "version": "2.1.0",
        "capabilities": {"streaming": true, "pushNotifications": false},
        "skills": [{"id": "summarise", "tags": ["text", "docs"]}],
        "maxTurns": 7
    })
}

/// An agent that SERVES its card at the card's route, writing the request's own route, method
/// and session into what it serves.
fn serving_the_card(card: &Value) -> String {
    format!(
        r#"
import json
from http.server import BaseHTTPRequestHandler, HTTPServer

CARD = json.loads({card:?})


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        served = dict(CARD)
        served["readAt"] = self.path
        served["readWith"] = self.command
        served["readInSession"] = self.headers.get(
            "X-Amzn-Bedrock-AgentCore-Runtime-Session-Id"
        )
        body = json.dumps(served).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, template, *held):
        return None


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#,
        card = card.to_string()
    )
}

/// An agent that answers the card's route with an ERROR status instead of a card, as a
/// deployment whose card endpoint is failing does.
fn serving_an_error_at_the_card_route(status: u16) -> String {
    format!(
        r#"
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"no card here"
        self.send_response({status})
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, template, *held):
        return None


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#
    )
}

/// An agent that stands up no server at all: it registers only the entry point an invocation is
/// delivered to, so it serves no card at the route a card is read at.
const SERVING_ONLY_ITS_INVOCATION: &str = r#"
from bedrock_agentcore.runtime import BedrockAgentCoreApp

app = BedrockAgentCoreApp()


@app.entrypoint
def invoke(payload):
    return {"answer": "invoked"}


app.run()
"#;

/// RULE: `GetAgentCard` reports the document the deployed code served at the card's route, in
/// the session the request named — and that session is one a later call of the plane addresses,
/// because the read really reached the agent in it.
#[tokio::test]
async fn the_card_reported_is_the_one_the_deployed_code_served() {
    let router = build_router();
    let case = "an agent whose code serves its card at the card's route";
    create_bucket(&router, case).await;
    let role = create_role(&router, case, "cardAgent-role").await;
    let key = "cardAgent/main.py";
    let card = deployed_card();
    put_object(&router, case, key, &serving_the_card(&card)).await;
    let runtime_arn = create_runtime(&router, case, "cardAgent", &role, key).await;

    let answered = get_agent_card(&router, &runtime_arn, None).await;
    let answered_text = answered.text();
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from GetAgentCard, got {} with {answered_text:?}",
        answered.status
    );
    let served = answered.document();
    for (name, value) in card.as_object().expect("the deployed card is an object") {
        assert_eq!(
            served.get(name),
            Some(value),
            "case {case:?}: expected the card's {name:?} to be reported as {value}, got \
             {answered_text:?}"
        );
    }
    // The card really came from a GET of the card's own route, in the session the request
    // named: the deployed handler wrote each of the three itself.
    assert_eq!(
        served.get("readAt").and_then(Value::as_str),
        Some(CARD_ROUTE),
        "case {case:?}: expected the read to reach the agent at {CARD_ROUTE:?}, got \
         {answered_text:?}"
    );
    assert_eq!(
        served.get("readWith").and_then(Value::as_str),
        Some("GET"),
        "case {case:?}: expected the read to reach the agent as a GET, got {answered_text:?}"
    );
    assert_eq!(
        served.get("readInSession").and_then(Value::as_str),
        Some(SESSION),
        "case {case:?}: expected the read to reach the agent in the session the request named, \
         got {answered_text:?}"
    );
    assert_eq!(
        answered.session, SESSION,
        "case {case:?}: expected the answer to report the session the read ran in ({SESSION:?}), \
         got {:?}",
        answered.session
    );

    // Read back: the session the card read ran in is a session of this agent, so stopping it
    // succeeds — and stopping it a second time finds nothing left to stop.
    let stopped = stop_runtime_session(&router, &runtime_arn, SESSION).await;
    assert_eq!(
        stopped.status,
        200,
        "case {case:?}: expected StopRuntimeSession to stop the session the card read ran in, \
         got {} with {:?}",
        stopped.status,
        stopped.text()
    );
    let again = stop_runtime_session(&router, &runtime_arn, SESSION).await;
    assert_eq!(
        (again.status, again.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected the stopped session to have nothing left to stop, got {} with \
         {:?}",
        again.status,
        again.text()
    );
}

/// RULE: a read that resolves to no endpoint is the modelled 404 naming the qualifier and the
/// agent it asked for, and a deployment that serves no card at the card's route is the modelled
/// 424 — in neither case is a card composed for the caller.
#[tokio::test]
async fn a_read_that_resolves_to_no_card_is_refused_and_composes_none() {
    let router = build_router();
    let case = "an agent whose code stands up no server for the card's route";
    create_bucket(&router, case).await;
    let role = create_role(&router, case, "cardlessAgent-role").await;
    let key = "cardlessAgent/main.py";
    put_object(&router, case, key, SERVING_ONLY_ITS_INVOCATION).await;
    let runtime_arn = create_runtime(&router, case, "cardlessAgent", &role, key).await;

    let answered = get_agent_card(&router, &runtime_arn, None).await;
    assert_eq!(
        (answered.status, answered.error_code().as_str()),
        (424, "RuntimeClientError"),
        "case {case:?}: expected the modelled 424 RuntimeClientError, got {} with {:?}",
        answered.status,
        answered.text()
    );
    assert!(
        answered.message().contains(CARD_ROUTE),
        "case {case:?}: expected the refusal to name the route a card is read at, got {:?}",
        answered.message()
    );

    // An agent whose card endpoint answers with an ERROR status served no card either, and
    // the refusal reports the status that endpoint answered. (case, that status)
    let erroring: [(&str, u16); 2] = [
        ("an agent whose card endpoint answers a client error", 404),
        ("an agent whose card endpoint answers a server error", 503),
    ];
    for (case, status) in erroring {
        let name = format!("erroringCardAgent{status}");
        let role = create_role(&router, case, &format!("{name}-role")).await;
        let key = format!("{name}/main.py");
        put_object(
            &router,
            case,
            &key,
            &serving_an_error_at_the_card_route(status),
        )
        .await;
        let runtime_arn = create_runtime(&router, case, &name, &role, &key).await;
        let answered = get_agent_card(&router, &runtime_arn, None).await;
        assert_eq!(
            (answered.status, answered.error_code().as_str()),
            (424, "RuntimeClientError"),
            "case {case:?}: expected the modelled 424 RuntimeClientError, got {} with {:?}",
            answered.status,
            answered.text()
        );
        let expected = format!(
            "Received error ({status}) from agent card endpoint. Please check your CloudWatch \
             logs for more information."
        );
        assert_eq!(
            answered.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            answered.message()
        );
    }

    // (case, the ARN the read addresses, the qualifier it names)
    let unresolved: [(&str, String, Option<&str>); 3] = [
        (
            "an alias naming no endpoint on an agent that does exist",
            runtime_arn.clone(),
            Some("prod"),
        ),
        (
            "an ARN no runtime was ever created under",
            "arn:aws:bedrock-agentcore:us-east-1:000000000000:runtime/neverMade-abcdefghij"
                .to_string(),
            None,
        ),
        (
            "a value that is no agent runtime ARN at all",
            "not-an-arn".to_string(),
            None,
        ),
    ];
    for (case, arn, qualifier) in unresolved {
        let answered = get_agent_card(&router, &arn, qualifier).await;
        assert_eq!(
            (answered.status, answered.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled 404 ResourceNotFoundException, got {} with \
             {:?}",
            answered.status,
            answered.text()
        );
        let expected = format!(
            "No endpoint or agent found with qualifier '{}' for agent '{arn}'",
            qualifier.unwrap_or(DEFAULT_QUALIFIER)
        );
        assert_eq!(
            answered.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            answered.message()
        );
    }
}
