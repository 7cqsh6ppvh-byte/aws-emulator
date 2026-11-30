// SPDX-License-Identifier: CC0-1.0

//! WHEN the evidence of one `CUSTOM`-authorized request to a deployed stage becomes readable —
//! the stage's own access-log record, and the run (or the absence of a run) of the function
//! behind the method.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > A deployed stage performs EVERYTHING one request owes before it answers that request: the
//! > decision its method's `CUSTOM` authorizer returned for the value carried at the
//! > authorizer's `identitySource`, the integration's run where that decision admitted the
//! > call, and the ONE access-log record `Stage$accessLogSettings` owe the destination they
//! > name. None of it is owed to a later clock, so a client holding the answer already holds
//! > every consequence of it: its NEXT call to CloudWatch Logs reads the stage's record of that
//! > request — the answer's own status, the id the answer reported it under and the
//! > stage-qualified path addressed — and reads the backing function's own group holding a run
//! > of it only for a request the authorizer admitted. One answered request leaves exactly one
//! > record, and a refused one leaves no run.
//!
//! `Stage$accessLogSettings` carries "the Amazon Resource Name (ARN) of the CloudWatch Logs log
//! group" the records go to and the `format` they are rendered by, and
//! `Authorizer$authorizerResultTtlInSeconds` "if it equals 0, authorization caching is
//! disabled", so every row's own token reaches the function. What the rule adds to the decision
//! itself is the INSTANT the evidence exists at: a client (or a scripted check) that reads the
//! destination straight after the answer must not have to wait for a delivery to catch up,
//! because the stage has nothing left to do for a request it has already answered.
//!
//! The rows differ along what the rule generalises over: WHAT the authorizer's function returned
//! for the presented token (an `Allow` naming the invoked method, an explicit `Deny`, an `Allow`
//! naming another method of the same api), whether the identity source is carried at all, and
//! HOW the request addressed the stage (the api's own `execute-api` host, and the emulator's own
//! endpoint with the api named in the path behind the reserved `/_aws` namespace) — so neither
//! the decision class nor the addressing can be what makes the evidence arrive in time.
//!
//! Every read below is taken ONCE, immediately after the answer, with nothing polled and nothing
//! slept: the assertion is about what is already there, so a loop would hide exactly the defect
//! this suite exists to catch. Nothing here is graded on how fast the host runs — the work is
//! sequential and in process, and the reads happen after it.
//!
//! What the neighbouring suites pin, and this one does not repeat:
//! [`crate::stage_authorizer_deny_blocks_the_backend`] pins the DECISIONS and the record's whole
//! rendering (awaiting each delivery), and [`crate::stage_authorizer_decision_on_the_served_wire`]
//! pins the same answers as a client reading a socket sees them. The stage both of them stand up
//! is the stage this suite reuses, so none of the three can disagree about the wiring.
//!
//! Only a cross-service suite can pin this: the api, the authorizer record, the stage and its
//! logging configuration are API Gateway's, both functions are AWS Lambda's, and the groups every
//! piece of evidence is read from are CloudWatch Logs' — all three on ONE engine, as
//! `core/router/src/lib.rs` mounts them.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::stage_authorizer_deny_blocks_the_backend::{
    delivered, deployed, emulator, ACCESS_GROUP, BACKEND_FUNCTION, BACKEND_MARKER, EXPLICIT_DENY,
    IDENTITY_HEADER, NOT_AUTHORIZED, REGION, RESOURCE_PATH, STAGE, UNAUTHORIZED_MESSAGE,
};

/// The header API Gateway reports the id of the request it processed in, which the access-log
/// record's `$context.requestId` has to equal.
///
/// `pub(crate)` with [`Addressing`], [`Row`], [`Answered`], [`invoke`] and [`backend_runs`]: the
/// sibling suite that asserts the STABILITY of the same evidence over a sequence of requests
/// ([`crate::stage_authorizer_absence_holds_under_repetition`]) drives the stage through this one
/// harness rather than a copy of it, so neither suite can address the stage differently from the
/// other or read a different answer off it.
pub(crate) const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The emulator's own endpoint, as a client on this machine reaches it: a loopback authority,
/// which names no service to the front door, so such a client addresses the data plane by the
/// reserved path prefix instead of by host.
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// How the request addresses the deployed stage.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Addressing {
    /// The api's own `{api-id}.execute-api.{region}.amazonaws.com` host, which is the address
    /// API Gateway publishes for a deployed stage.
    InvokeHost,
    /// The emulator's own endpoint, with the api named in the path behind the reserved `/_aws`
    /// namespace — how a client that resolves AWS's own hostnames nowhere reaches the same stage.
    EndpointInThePath,
}

impl Addressing {
    /// The request target and the `host` field one row sends, given the api and the marker the
    /// request carries.
    fn target(self, api: &str, marker: &str) -> (String, String) {
        let path = format!("/{STAGE}/{RESOURCE_PATH}?marker={marker}");
        match self {
            Self::InvokeHost => (path, format!("{api}.execute-api.{REGION}.amazonaws.com")),
            Self::EndpointInThePath => (
                format!("/_aws/execute-api/{api}{path}"),
                OWN_ENDPOINT.to_string(),
            ),
        }
    }
}

/// One row: the token presented, how the request is addressed, and what the stage owes it.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    /// The value at the authorizer's identity source, or `None` for a request carrying none.
    pub(crate) token: Option<&'static str>,
    pub(crate) addressing: Addressing,
    /// The status the stage answers.
    pub(crate) status: u16,
    /// The sentence a refused answer states, or `None` for the row the integration serves.
    pub(crate) message: Option<&'static str>,
    /// Whether the method's integration — the backend function — runs at all.
    pub(crate) backend_runs: bool,
}

/// The table the rule is asserted over.
const ROWS: &[Row] = &[
    Row {
        case: "a token whose policy allows the invoked method, on the api's own invoke host",
        token: Some("allow-me"),
        addressing: Addressing::InvokeHost,
        status: 200,
        message: None,
        backend_runs: true,
    },
    Row {
        case: "a token whose policy explicitly denies the invoked method",
        token: Some("deny-me"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
    Row {
        case: "a token whose policy allows another method of the same api",
        token: Some("other-method"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(NOT_AUTHORIZED),
        backend_runs: false,
    },
    Row {
        case: "a request carrying nothing at the identity source",
        token: None,
        addressing: Addressing::InvokeHost,
        status: 401,
        message: Some(UNAUTHORIZED_MESSAGE),
        backend_runs: false,
    },
    Row {
        case: "the same explicit deny, reached with the endpoint carried in the path",
        token: Some("deny-me"),
        addressing: Addressing::EndpointInThePath,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
    Row {
        case: "an allowed call reached with the endpoint carried in the path",
        token: Some("allow-me"),
        addressing: Addressing::EndpointInThePath,
        status: 200,
        message: None,
        backend_runs: true,
    },
];

/// One answered request: its status, its body verbatim and the id the answer reported it under.
pub(crate) struct Answered {
    pub(crate) status: u16,
    body: Bytes,
    pub(crate) request_id: Option<String>,
}

impl Answered {
    /// The body as text.
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON, `Null` when it is not JSON at all.
    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The sentence a refused answer carries. A gateway response words it under `message` or
    /// under `Message` depending on which response it is, so both spellings are read.
    pub(crate) fn message(&self) -> String {
        let body = self.json();
        ["message", "Message"]
            .into_iter()
            .filter_map(|name| body.get(name).and_then(Value::as_str))
            .find(|stated| !stated.is_empty())
            .unwrap_or_default()
            .to_string()
    }
}

/// One request to the deployed stage, carrying the identity source the authorizer declares and
/// no credential — as a client of a custom-authorized method sends none.
pub(crate) async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    marker: &str,
    row: &Row,
) -> Answered {
    let (path, host) = row.addressing.target(api, marker);
    let mut builder = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{path}"))
        .header("host", &host);
    if let Some(token) = row.token {
        builder = builder.header(IDENTITY_HEADER, token);
    }
    let response = router
        .dispatch(builder.body(Bytes::new()).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        body,
        request_id: parts
            .headers
            .get(REQUEST_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
    }
}

/// The principal a row published, as the record's own format reports it: a request the authorizer
/// never decided publishes none, which an unresolved reference renders as the placeholder AWS
/// writes an access-log field it has no value for as.
fn published_principal(row: &Row) -> String {
    match row.message {
        Some(_) => service_common::api_gateway_access_logs::UNRESOLVED_VALUE.to_string(),
        None => format!("principal-{}", row.token.unwrap_or_default()),
    }
}

/// The messages of `group` that report a run of the backend, as its own printed marker names one.
pub(crate) fn backend_runs(messages: &[String]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.contains(BACKEND_MARKER))
        .cloned()
        .collect()
}

/// RULE: a stage has nothing left to do for a request it has answered — its access-log record
/// and the backing function's run are both readable on the client's very next call, one record
/// per answered request and a run only where the authorizer admitted the call.
#[tokio::test]
async fn every_observable_of_an_answered_request_is_readable_without_waiting() {
    let mut router = emulator();
    let api = deployed(&router).await;
    let backend_group = format!("/aws/lambda/{BACKEND_FUNCTION}");

    // Nothing has been asked of the stage yet, so the backend has left nothing behind: an
    // absence asserted below is one this run produced rather than one that was always there.
    let before = delivered(&router, &backend_group).await.unwrap_or_default();
    assert!(
        backend_runs(&before).is_empty(),
        "before any request: expected no run of the backend in {backend_group:?}, got {before:?}"
    );

    let mut answered_requests = 0_usize;
    let mut admitted_requests = 0_usize;
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let marker = format!("marker-{index}");

        // The invoke is answered on a router that VERIFIES request signatures, as the emulator
        // does when it is started with request authentication on; the suite's own reads carry no
        // real signature, so verification goes back off for them.
        router.set_request_authentication(true);
        let answer = invoke(&router, &api, &marker, row).await;
        router.set_request_authentication(false);
        answered_requests += 1;
        if row.backend_runs {
            admitted_requests += 1;
        }

        assert_eq!(
            answer.status,
            row.status,
            "case {case:?}: expected HTTP {} from the stage, got {} with {:?}",
            row.status,
            answer.status,
            answer.text()
        );
        match row.message {
            Some(sentence) => assert_eq!(
                answer.message(),
                sentence,
                "case {case:?}: expected the refusal {sentence:?}, got {:?}",
                answer.text()
            ),
            None => assert_eq!(
                answer.json(),
                json!({ "ran": marker }),
                "case {case:?}: expected the integration's own answer for {marker:?}, got {:?}",
                answer.text()
            ),
        }
        let request_id = answer
            .request_id
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the answer reported no request id"));

        // ONE read of the destination, with nothing awaited: the record of the request just
        // answered is already there, and it is the only one that request left.
        let records = delivered(&router, ACCESS_GROUP).await.unwrap_or_default();
        assert_eq!(
            records.len(),
            answered_requests,
            "case {case:?}: expected {ACCESS_GROUP:?} to hold {answered_requests} record(s) the \
             moment the client was answered, got {records:?}"
        );
        let mine: Vec<&String> = records
            .iter()
            .filter(|message| message.contains(&request_id))
            .collect();
        assert_eq!(
            mine.len(),
            1,
            "case {case:?}: expected exactly one record of the request {request_id:?} in \
             {ACCESS_GROUP:?}, got {records:?}"
        );
        let logged: Value = serde_json::from_str(mine[0]).unwrap_or(Value::Null);
        assert_eq!(
            logged,
            json!({
                "requestId": request_id,
                "path": format!("/{STAGE}/{RESOURCE_PATH}"),
                "status": row.status.to_string(),
                "principal": published_principal(row),
            }),
            "case {case:?}: expected the stage's own record of this request, got {:?}",
            mine[0]
        );

        // And ONE read of the backing function's own group: it has run exactly as often as the
        // authorizer admitted a call, and this request's marker is there only if it was admitted.
        let held = delivered(&router, &backend_group).await.unwrap_or_default();
        let runs = backend_runs(&held);
        assert_eq!(
            runs.len(),
            admitted_requests,
            "case {case:?}: expected {admitted_requests} run(s) of the backend in \
             {backend_group:?} the moment the client was answered, got {held:?}"
        );
        let wanted = format!("{BACKEND_MARKER} {marker}");
        let ran = runs.iter().any(|message| message.contains(&wanted));
        assert_eq!(
            ran, row.backend_runs,
            "case {case:?}: expected the backend to have run={} for {marker:?}, got the group \
             {backend_group:?} holding {held:?}",
            row.backend_runs
        );
    }
}
