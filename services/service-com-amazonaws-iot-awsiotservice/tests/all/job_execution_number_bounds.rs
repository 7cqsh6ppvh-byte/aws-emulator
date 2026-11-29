// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the `executionNumber` a request may address a job
//! execution by, over both operations of this plane that bind the member:
//! `DescribeJobExecution` (`GET /things/{thingName}/jobs/{jobId}?executionNumber=…`) and
//! `DeleteJobExecution`
//! (`DELETE /things/{thingName}/jobs/{jobId}/executionNumber/{executionNumber}`).
//!
//! The rule under test: a device's executions of a job are numbered from the first
//! ordinal upward (`executionNumber` is "a number that identifies a particular job
//! execution on a particular device"), so a value BELOW the first ordinal names no
//! ordinal at all and the request is refused as malformed — the modelled
//! `InvalidRequestException` (HTTP 400) — while a value that IS an ordinal and addresses
//! no execution the pair holds is the modelled `ResourceNotFoundException` (HTTP 404), the
//! answer a client may retry. Nothing bounds the ordinals from above: they count up
//! without a published ceiling.
//!
//! The table spans the class the rule generalises over: the published lower bound itself,
//! the value one past it, further values below it, the extreme of the member's `long`
//! domain on both sides, and ordinals above the one the device holds — and every row is
//! exercised against both operations, signed for the `iot` signing name through
//! `MultiServiceRouter::dispatch`.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use service_common::iot_job_executions::{FIRST_EXECUTION_NUMBER, STATUS_QUEUED};
use smithy_server_runtime::MultiServiceRouter;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

/// `x-amzn-errortype` for the shape AWS IoT names QUALIFIED with its API doc namespace.
const INVALID_REQUEST: &str = "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";
/// `x-amzn-errortype` for the not-found shape, which this plane names bare.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence this plane refuses an `executionNumber` outside the ordinals with. Fixed
/// text with no variable part: the number the request made up is not echoed back.
const INVALID_EXECUTION_NUMBER: &str = "Execution number is invalid.";

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it.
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

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    async fn create_thing(&self, thing_name: &str) -> Reply {
        self.call("POST", &format!("/things/{thing_name}"), Some(&json!({})))
            .await
    }

    async fn create_job(&self, job_id: &str, request: &Value) -> Reply {
        self.call("PUT", &format!("/jobs/{job_id}"), Some(request))
            .await
    }

    /// `DescribeJobExecution` with the `executionNumber` query the row asks for.
    async fn describe(&self, thing_name: &str, job_id: &str, number: Option<i64>) -> Reply {
        let query = number
            .map(|number| format!("?executionNumber={number}"))
            .unwrap_or_default();
        self.call(
            "GET",
            &format!("/things/{thing_name}/jobs/{job_id}{query}"),
            None,
        )
        .await
    }

    /// `DeleteJobExecution`, whose `executionNumber` is a required URI label.
    async fn delete(&self, thing_name: &str, job_id: &str, number: i64, force: bool) -> Reply {
        let query = if force { "?force=true" } else { "" };
        self.call(
            "DELETE",
            &format!("/things/{thing_name}/jobs/{job_id}/executionNumber/{number}{query}"),
            None,
        )
        .await
    }
}

/// The ARN a `targets` entry names a device by.
fn target_arn(thing_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}")
}

/// One row of the `executionNumber` table.
struct NumberCase {
    case: &'static str,
    number: i64,
    /// The status both operations must answer the row with.
    status: u16,
    code: &'static str,
}

/// RULE: an `executionNumber` below the first execution ordinal names no ordinal at all,
/// so every operation that binds the member refuses it as a malformed request (400
/// `InvalidRequestException`, the fixed sentence above) rather than reporting it as a
/// missing execution; an ordinal the pair simply has no execution for is the 404 a client
/// may retry.
#[tokio::test]
async fn an_execution_number_outside_the_ordinals_is_a_bad_request() {
    let emulator = Emulator::new();
    let thing = "exnum-device";
    let job_id = "exnum-job";
    let registered = emulator.create_thing(thing).await;
    assert_eq!(
        registered.status, 200,
        "the targeted device must be registrable, got {} {:?}",
        registered.status, registered.body
    );
    let created = emulator
        .create_job(
            job_id,
            &json!({
                "targets": [target_arn(thing)],
                "document": r#"{"operation":"reboot"}"#,
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the job must be creatable, got {} {:?}",
        created.status, created.body
    );

    // The rows walk the boundary: the published first ordinal, the value one past it, the
    // values below it, the far end of the member's `long` domain on both sides, and
    // ordinals above the one the device holds.
    let cases: &[NumberCase] = &[
        NumberCase {
            case: "the first ordinal itself",
            number: FIRST_EXECUTION_NUMBER,
            status: 200,
            code: "",
        },
        NumberCase {
            case: "one below the first ordinal",
            number: FIRST_EXECUTION_NUMBER - 1,
            status: 400,
            code: INVALID_REQUEST,
        },
        NumberCase {
            case: "a negative number",
            number: -1,
            status: 400,
            code: INVALID_REQUEST,
        },
        NumberCase {
            case: "far below the first ordinal",
            number: -4_294_967_296,
            status: 400,
            code: INVALID_REQUEST,
        },
        NumberCase {
            case: "the smallest value the member's long admits",
            number: i64::MIN,
            status: 400,
            code: INVALID_REQUEST,
        },
        NumberCase {
            case: "an ordinal the device has no execution for",
            number: FIRST_EXECUTION_NUMBER + 1,
            status: 404,
            code: NOT_FOUND,
        },
        NumberCase {
            case: "a far higher ordinal, which is bounded by nothing",
            number: 4_294_967_296,
            status: 404,
            code: NOT_FOUND,
        },
        NumberCase {
            case: "the largest value the member's long admits",
            number: i64::MAX,
            status: 404,
            code: NOT_FOUND,
        },
    ];

    for case in cases {
        let label = case.case;
        let read = emulator.describe(thing, job_id, Some(case.number)).await;
        assert_eq!(
            read.status, case.status,
            "case {label:?}: reading executionNumber={} must answer {}, got {} {:?}",
            case.number, case.status, read.status, read.body
        );
        if case.status == 200 {
            assert_eq!(
                read.body["execution"]["executionNumber"].as_i64(),
                Some(case.number),
                "case {label:?}: the read must report the execution it addressed, got {:?}",
                read.body
            );
            continue;
        }
        assert_eq!(
            read.error_code.as_deref(),
            Some(case.code),
            "case {label:?}: expected the error shape {}, got {:?} {:?}",
            case.code,
            read.error_code,
            read.body
        );
        if case.status == 400 {
            assert_eq!(
                read.message(),
                INVALID_EXECUTION_NUMBER,
                "case {label:?}: expected the fixed refusal sentence, got {:?}",
                read.body
            );
        } else {
            // The not-found names the pair it found no execution for, so the two answers
            // are distinguishable by more than their status.
            let message = read.message();
            assert!(
                message.contains(thing) && message.contains(job_id),
                "case {label:?}: the not-found must name {thing} and {job_id}, \
                 got {message:?}"
            );
        }

        // The DELETE of the same number answers the same class: the member means the same
        // thing wherever it is bound, and a label carries no different rule than a query.
        let deleted = emulator.delete(thing, job_id, case.number, true).await;
        assert_eq!(
            (deleted.status, deleted.error_code.as_deref()),
            (case.status, Some(case.code)),
            "case {label:?}: deleting executionNumber={} must answer {} {}, got {} {:?} {:?}",
            case.number,
            case.status,
            case.code,
            deleted.status,
            deleted.error_code,
            deleted.body
        );
        if case.status == 400 {
            assert_eq!(
                deleted.message(),
                INVALID_EXECUTION_NUMBER,
                "case {label:?}: the delete states the same fixed sentence, got {:?}",
                deleted.body
            );
        }
    }

    // Every refusal above wrote nothing: the device's one execution is still there, still
    // queued, and still the one a request naming no number reports.
    let read = emulator.describe(thing, job_id, None).await;
    assert_eq!(
        (
            read.status,
            read.body["execution"]["status"].as_str(),
            read.body["execution"]["executionNumber"].as_i64(),
        ),
        (200, Some(STATUS_QUEUED), Some(FIRST_EXECUTION_NUMBER)),
        "the device's execution must survive every refusal, got {} {:?}",
        read.status,
        read.body
    );
}
