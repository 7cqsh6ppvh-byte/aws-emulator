// SPDX-License-Identifier: CC0-1.0

//! The TRACE HEADER an execution reports, over every form a caller can supply one in.
//!
//! The RULE under test: **an execution belongs to exactly one X-Ray trace chain, and the
//! `traceHeader` every report of that execution carries is the tracing header of that
//! chain — the caller's own value where the start supplied one that NAMES a chain in
//! X-Ray's own form (a `Root` field holding a `1-<8 hex>-<24 hex>` trace id, taken from the
//! `X-Amzn-Trace-Id` header in preference to the request body), and a header naming a chain
//! STARTED for the run where the start named none: no header, the empty value the modelled
//! `TraceHeader` (len 0..256) admits, or text that names no chain at all.** So the member is
//! never empty and never absent, the sampling decision a client took travels the chain it
//! named, and a chain this service started carries the decision the run is recorded under.
//!
//! The rows differ along what the rule generalises over: whether a value was supplied at
//! all, whether it names a chain, which fields it carries beside the root, the decision it
//! took, and its LENGTH at both ends of the modelled bound. Each row is driven through both
//! start paths — `StartExecution` read back with `DescribeExecution`, and
//! `StartSyncExecution`, whose own response is the only report a synchronous caller gets.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sfn_awsstepfunctions::EmulatedService;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside the modelled `Arn` length (1..256).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// A definition whose single `Pass` state succeeds, so a run of either workflow type ends
/// without anything standing in for work.
const ONE_STATE: &str = r#"{"StartAt":"Only","States":{"Only":{"Type":"Pass","End":true}}}"#;

/// A trace id of X-Ray's own form (`1-<8 hex>-<24 hex>`), and a span id (16 hex digits),
/// for the rows whose caller names a chain of its own.
const SUPPLIED_ROOT: &str = "1-5759e988-bd862e3fe1be46a994272793";
const SUPPLIED_SPAN: &str = "53995c3f42cd8ad8";

/// A second chain, for the row that names one in the HTTP header and another in the body.
const HEADER_ROOT: &str = "1-67891233-abcdef012345678912345678";

/// The modelled `TraceHeader` bound (len 0..256), from
/// `smithy_query(query="operation",operation="StartExecution")`: what a reported header may
/// carry at most, which every row's answer is held to.
const MAX_TRACE_HEADER_CHARS: usize = 256;

/// The HTTP header a tracing context travels on, which `traceHeader`'s own documentation
/// names: "all Amazon Web Services services use the X-Amzn-Trace-Id header from the HTTP
/// request".
const TRACE_HEADER: &str = "x-amzn-trace-id";

/// What a row expects the run to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The caller named the chain: its own value is carried as written.
    CarriedAsWritten,
    /// The caller named none: the run reports the chain started for it, under the decision
    /// this row expects.
    StartedChain { sampled: bool },
}

/// One row of the supplied-value table.
struct Row {
    case: &'static str,
    /// The `traceHeader` the start's BODY carries, or `None` to send none at all.
    supplied: Option<String>,
    expected: Expected,
}

/// Every form a start can supply the member in, and what the run then reports.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no traceHeader at all",
            supplied: None,
            expected: Expected::StartedChain { sampled: true },
        },
        Row {
            // The empty value the modelled length bound (0..256) admits carries no chain,
            // so it names none.
            case: "the empty value the length bound admits",
            supplied: Some(String::new()),
            expected: Expected::StartedChain { sampled: true },
        },
        Row {
            case: "text that is no tracing header at all",
            supplied: Some("an-opaque-correlation-id".to_string()),
            expected: Expected::StartedChain { sampled: true },
        },
        Row {
            case: "a root that is not a trace id, sampled",
            supplied: Some("Root=not-a-trace-id;Sampled=1".to_string()),
            expected: Expected::StartedChain { sampled: true },
        },
        Row {
            // The decision the client took travels the chain even where the chain it named
            // had to be replaced.
            case: "a root that is not a trace id, unsampled",
            supplied: Some("Root=not-a-trace-id;Sampled=0".to_string()),
            expected: Expected::StartedChain { sampled: false },
        },
        Row {
            case: "the longest value the length bound admits, naming no chain",
            supplied: Some("n".repeat(MAX_TRACE_HEADER_CHARS)),
            expected: Expected::StartedChain { sampled: true },
        },
        Row {
            case: "a sampled chain",
            supplied: Some(format!("Root={SUPPLIED_ROOT};Sampled=1")),
            expected: Expected::CarriedAsWritten,
        },
        Row {
            case: "a chain that took no decision",
            supplied: Some(format!("Root={SUPPLIED_ROOT}")),
            expected: Expected::CarriedAsWritten,
        },
        Row {
            case: "an unsampled chain",
            supplied: Some(format!("Root={SUPPLIED_ROOT};Sampled=0")),
            expected: Expected::CarriedAsWritten,
        },
        Row {
            case: "a chain naming a parent span",
            supplied: Some(format!(
                "Root={SUPPLIED_ROOT};Parent={SUPPLIED_SPAN};Sampled=1"
            )),
            expected: Expected::CarriedAsWritten,
        },
        Row {
            case: "a chain beside a field of the caller's own",
            supplied: Some(format!("Root={SUPPLIED_ROOT};Tenant=alpha")),
            expected: Expected::CarriedAsWritten,
        },
    ]
}

// ---------------------------------------------------------------------------
// The harness
// ---------------------------------------------------------------------------

/// One emulator: Step Functions alone, on its own engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// A SigV4 `Authorization` whose credential scope names this service, which is what
    /// routes the request. The signature itself is never checked here.
    fn authorization() -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/states/\
             aws4_request, SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
        )
    }

    /// One call over this service's `awsJson1_0` wire, requiring a 200, with `headers` put on
    /// the HTTP request beside the signed ones.
    async fn sfn_with(&self, operation: &str, body: &Value, headers: &[(&str, &str)]) -> Value {
        let host = format!("states.{REGION}.amazonaws.com");
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/"))
            .header("host", &host)
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("AWSStepFunctions.{operation}"))
            .header("authorization", Self::authorization());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let parsed: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        assert_eq!(
            status, 200,
            "{operation}: expected 200, got {status} with body {parsed}"
        );
        parsed
    }

    /// One call with nothing but the signed headers.
    async fn sfn(&self, operation: &str, body: &Value) -> Value {
        self.sfn_with(operation, body, &[]).await
    }

    /// One state machine of `sm_type` running [`ONE_STATE`], with tracing `enabled` or not.
    async fn given_state_machine(&self, name: &str, sm_type: &str, enabled: bool) -> String {
        let created = self
            .sfn(
                "CreateStateMachine",
                &json!({
                    "name": name,
                    "definition": ONE_STATE,
                    "roleArn": ROLE_ARN,
                    "type": sm_type,
                    "tracingConfiguration": { "enabled": enabled },
                }),
            )
            .await;
        text(&created, "stateMachineArn")
    }
}

/// The text member `name` of `body`.
fn text(body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a {name:?} in {body}"))
        .to_string()
}

/// Whether `value` is a trace id of X-Ray's own form: `1-<8 hex>-<24 hex>`. Spelled out
/// here rather than imported, so the test states the form it expects.
fn is_trace_id(value: &str) -> bool {
    let fields: Vec<&str> = value.split('-').collect();
    let hex = |field: &str, digits: usize| {
        field.len() == digits && field.bytes().all(|byte| byte.is_ascii_hexdigit())
    };
    matches!(fields.as_slice(), ["1", time, unique] if hex(time, 8) && hex(unique, 24))
}

/// The value of the field `name` of the tracing header `header`.
fn field_of<'h>(header: &'h str, name: &str) -> Option<&'h str> {
    header
        .split(';')
        .filter_map(|field| field.split_once('='))
        .find(|(field, _)| *field == name)
        .map(|(_, value)| value)
}

/// What the run must report, judged against the row's expectation.
fn assert_reported(case: &str, path: &str, supplied: Option<&str>, expected: Expected, body: &Value) {
    let reported = body
        .get("traceHeader")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?} ({path}): expected a traceHeader, got {body}"));
    assert!(
        !reported.is_empty(),
        "case {case:?} ({path}): expected the chain the run belongs to, got an empty value"
    );
    assert!(
        reported.is_ascii() && reported.chars().count() <= MAX_TRACE_HEADER_CHARS,
        "case {case:?} ({path}): expected a value inside the modelled TraceHeader bound, \
         got {reported:?}"
    );
    match expected {
        Expected::CarriedAsWritten => assert_eq!(
            Some(reported),
            supplied,
            "case {case:?} ({path}): expected the caller's own header carried as written, \
             got {reported:?}"
        ),
        Expected::StartedChain { sampled } => {
            let root = field_of(reported, "Root").unwrap_or_default();
            assert!(
                is_trace_id(root),
                "case {case:?} ({path}): expected a chain of X-Ray's own form, got {reported:?}"
            );
            if let Some(supplied) = supplied.filter(|supplied| !supplied.is_empty()) {
                assert_ne!(
                    root, supplied,
                    "case {case:?} ({path}): a value naming no chain is not itself the chain, \
                     got {reported:?}"
                );
            }
            assert_eq!(
                field_of(reported, "Sampled"),
                Some(if sampled { "1" } else { "0" }),
                "case {case:?} ({path}): expected the decision the run was recorded under, \
                 got {reported:?}"
            );
            assert_eq!(
                field_of(reported, "Parent"),
                None,
                "case {case:?} ({path}): a chain that begins at this run hangs from no span, \
                 got {reported:?}"
            );
        }
    }
}

/// The row's `traceHeader` on a start request.
fn with_supplied(mut request: Value, supplied: Option<&str>) -> Value {
    if let (Some(supplied), Some(object)) = (supplied, request.as_object_mut()) {
        object.insert("traceHeader".to_string(), json!(supplied));
    }
    request
}

// ---------------------------------------------------------------------------
// An asynchronous run, read back through DescribeExecution
// ---------------------------------------------------------------------------

/// `DescribeExecution` reports the chain the execution belongs to, for every form the start
/// supplied the member in — and reports the SAME value on every read, because a read of an
/// execution changes nothing about it.
#[tokio::test]
async fn describe_execution_reports_the_chain_the_run_belongs_to() {
    let emulator = Emulator::new();
    let traced = emulator
        .given_state_machine("traced-standard", "STANDARD", true)
        .await;
    for (index, row) in rows().into_iter().enumerate() {
        let started = emulator
            .sfn(
                "StartExecution",
                &with_supplied(
                    json!({
                        "stateMachineArn": traced,
                        "name": format!("row-{index}"),
                        "input": "{}",
                    }),
                    row.supplied.as_deref(),
                ),
            )
            .await;
        let arn = text(&started, "executionArn");
        let described = emulator
            .sfn("DescribeExecution", &json!({ "executionArn": arn }))
            .await;
        assert_reported(
            row.case,
            "DescribeExecution",
            row.supplied.as_deref(),
            row.expected,
            &described,
        );
        // Read again: the chain is a fact about the run, so a second reader sees what the
        // first one did.
        let again = emulator
            .sfn("DescribeExecution", &json!({ "executionArn": arn }))
            .await;
        assert_eq!(
            again.get("traceHeader"),
            described.get("traceHeader"),
            "case {:?}: expected every read to report the same chain, got {again}",
            row.case
        );
    }
}

// ---------------------------------------------------------------------------
// A synchronous run, whose own response is the whole report
// ---------------------------------------------------------------------------

/// `StartSyncExecution` reports the same chain in its own response, which is the only place
/// a synchronous caller can obtain it.
#[tokio::test]
async fn a_synchronous_run_reports_the_chain_in_its_own_response() {
    let emulator = Emulator::new();
    let traced = emulator
        .given_state_machine("traced-express", "EXPRESS", true)
        .await;
    for row in rows() {
        let answered = emulator
            .sfn(
                "StartSyncExecution",
                &with_supplied(
                    json!({ "stateMachineArn": traced, "input": "{}" }),
                    row.supplied.as_deref(),
                ),
            )
            .await;
        assert_reported(
            row.case,
            "StartSyncExecution",
            row.supplied.as_deref(),
            row.expected,
            &answered,
        );
    }
}

// ---------------------------------------------------------------------------
// Where the chain is read from, and the decision a started chain carries
// ---------------------------------------------------------------------------

/// "Using the header is the preferred mechanism to identify a trace. StartExecution and
/// StartSyncExecution API operations can also use traceHeader from the body of the request
/// payload. If both sources are provided, Step Functions will use the header value
/// (preferred) over the value in the request body."
#[tokio::test]
async fn the_http_header_names_the_chain_in_preference_to_the_body() {
    let from_header = format!("Root={HEADER_ROOT};Sampled=1");
    let from_body = format!("Root={SUPPLIED_ROOT};Sampled=1");
    // (case, the HTTP header, the body member, the chain the run must report)
    let cases: [(&str, Option<&str>, Option<&str>, &str); 3] = [
        (
            "both sources name a chain",
            Some(&from_header),
            Some(&from_body),
            HEADER_ROOT,
        ),
        (
            "the header alone names one",
            Some(&from_header),
            None,
            HEADER_ROOT,
        ),
        (
            "the body alone names one",
            None,
            Some(&from_body),
            SUPPLIED_ROOT,
        ),
    ];
    let emulator = Emulator::new();
    let traced = emulator
        .given_state_machine("traced-sources", "STANDARD", true)
        .await;
    for (index, (case, header, body, chain)) in cases.into_iter().enumerate() {
        let request = with_supplied(
            json!({
                "stateMachineArn": traced,
                "name": format!("source-{index}"),
                "input": "{}",
            }),
            body,
        );
        let headers: Vec<(&str, &str)> = header
            .map(|header| vec![(TRACE_HEADER, header)])
            .unwrap_or_default();
        let started = emulator
            .sfn_with("StartExecution", &request, &headers)
            .await;
        let arn = text(&started, "executionArn");
        let described = emulator
            .sfn("DescribeExecution", &json!({ "executionArn": arn }))
            .await;
        let reported = text(&described, "traceHeader");
        assert_eq!(
            field_of(&reported, "Root"),
            Some(chain),
            "case {case:?}: expected the chain {chain:?} reported, got {reported:?}"
        );
    }
}

/// A chain STARTED for a run carries the decision that run is recorded under: a state
/// machine whose `tracingConfiguration` is enabled records the runs it is asked about, and
/// one whose configuration is disabled records none.
#[tokio::test]
async fn a_started_chain_carries_the_decision_the_run_is_recorded_under() {
    // (case, tracing enabled, the decision the started chain carries)
    let cases: [(&str, bool, &str); 2] = [
        ("a state machine that is tracing", true, "1"),
        ("a state machine that is not tracing", false, "0"),
    ];
    let emulator = Emulator::new();
    for (index, (case, enabled, decision)) in cases.into_iter().enumerate() {
        let machine = emulator
            .given_state_machine(&format!("decision-{index}"), "STANDARD", enabled)
            .await;
        let started = emulator
            .sfn(
                "StartExecution",
                &json!({
                    "stateMachineArn": machine,
                    "name": "decision",
                    "input": "{}",
                }),
            )
            .await;
        let arn = text(&started, "executionArn");
        let described = emulator
            .sfn("DescribeExecution", &json!({ "executionArn": arn }))
            .await;
        let reported = text(&described, "traceHeader");
        assert!(
            field_of(&reported, "Root").is_some_and(is_trace_id),
            "case {case:?}: expected a chain started for the run, got {reported:?}"
        );
        assert_eq!(
            field_of(&reported, "Sampled"),
            Some(decision),
            "case {case:?}: expected Sampled={decision}, got {reported:?}"
        );
    }
}
