// SPDX-License-Identifier: CC0-1.0

//! HOW THE TASK PLANES OF AWS IoT REFUSE A TASK ID, over the wire.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK client
//! would see rather than an internal function's return value.
//!
//! Two rules are under test, and they are about two different things a request can get wrong:
//!
//! * A `taskId` that satisfies its modelled constraints and names no task of this account is
//!   a statement about the RESOURCE: every operation of the bulk thing-provisioning plane
//!   that addresses ONE task by its id reports it with that plane's not-found refusal — HTTP
//!   404, the `ResourceNotFoundException` shape this service reports an absent resource with,
//!   and this family's own fixed sentence — never with the request-validation refusal, which
//!   tells a client its request is malformed. The ids below differ in form and in length,
//!   including one at the modelled maximum, so what the refusal turns on is the account's
//!   state and not the shape of the id.
//! * A `taskId` OUTSIDE its modelled `@length` is a statement about the REQUEST, refused 400
//!   with this service's own `InvalidRequestException` and the standard constraint envelope,
//!   whose clause quotes the id that was rejected beside the bound it broke. That holds for
//!   every member of this service that carries a task id, so the rows span the three task
//!   planes — bulk thing provisioning, the Device Defender audit, and the mitigation-action
//!   runs over an audit's findings — a URI label and a query parameter, and both the bounds
//!   those id types declare.
//!
//! The other side of the second rule is asserted too: the members whose length clause states
//! NO value still state none, so the rendering is keyed to the task-id member class and not
//! to the length class as a whole.
//!
//! What a listing of a task that DOES exist reports is the sibling suite
//! `bulk_thing_registration_reports`, which starts a task over the wire and reads its report
//! links back.

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request in this suite is signed for. No refusal here is regional, so no
/// assertion depends on it.
const REGION: &str = "ap-southeast-2";

/// `InvalidRequestException` as AWS IoT names it in `x-amzn-errortype`: the shape name, a
/// `:`, and the service's API doc namespace.
const QUALIFIED_INVALID_REQUEST: &str =
    "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";

/// The shape this service reports a resource it does not hold with, named bare the way the
/// framework's serializer writes it: the bulk-provisioning plane qualifies no shape of its
/// own.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence the bulk thing-provisioning task family states a miss with. It carries no
/// variable part at all, which is the other half of what the first rule asserts.
const MISSING_TASK: &str = "Task doesn't exist";

/// The two values of the modelled `ReportType` enum
/// (`smithy_query(query="shape",shape="ReportType")`).
const REPORT_TYPES: [&str; 2] = ["RESULTS", "ERRORS"];

/// The modelled maximum of `TaskId`, the type every bulk thing-provisioning operation binds
/// `taskId` to (`length 0..40`, no pattern:
/// `smithy_query(query="shape",shape="TaskId")`).
const TASK_ID_MAXIMUM: usize = 40;

/// The modelled maximum of `AuditTaskId`, the type the Device Defender audit plane binds
/// `taskId` to (`length 1..40, pattern ^[a-zA-Z0-9\-]+$`:
/// `smithy_query(query="shape",shape="AuditTaskId")`).
const AUDIT_TASK_ID_MAXIMUM: usize = 40;

/// The modelled maximum of `MitigationActionsTaskId`, the type the mitigation-action plane
/// binds `taskId` to (`length 1..128, pattern ^[a-zA-Z0-9_-]+$`:
/// `smithy_query(query="shape",shape="MitigationActionsTaskId")`).
const MITIGATION_TASK_ID_MAXIMUM: usize = 128;

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never checked
/// here — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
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
    /// The `x-amzn-errortype` header, verbatim — including any namespace the shape name is
    /// qualified with.
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The `message` the body carries, or `""` when it carries none.
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached the
/// way the production router reaches it.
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

    async fn call(&self, method: &str, path: &str) -> Reply {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::new())
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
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
            error_type,
            body,
        }
    }
}

/// The task ids below are built from these characters, which every `@pattern` the task planes
/// carry admits (`^[a-zA-Z0-9\-]+$` and `^[a-zA-Z0-9_-]+$`), so a row's only broken
/// constraint is the length bound it is about.
fn admissible_characters(length: usize) -> String {
    "a".repeat(length)
}

/// Well-formed `TaskId` values no `StartThingRegistrationTask` ever minted: they differ in
/// form and in length, and the last sits exactly on the modelled maximum, so none of them is
/// refused for its shape.
fn task_ids_naming_no_task() -> Vec<String> {
    vec![
        "t".to_string(),
        "00000000-0000-4000-8000-000000000000".to_string(),
        "task.nobody_started+ever".to_string(),
        admissible_characters(TASK_ID_MAXIMUM),
    ]
}

/// RULE: a `taskId` within its modelled constraints that names no thing-registration task is
/// reported missing — HTTP 404, the not-found shape, this family's sentence — by every
/// operation of the plane that addresses one task by its id, whatever the id's form or length
/// and whatever else the request asks for.
#[tokio::test]
async fn a_task_id_that_names_no_task_is_reported_missing_by_the_plane() {
    for task_id in task_ids_naming_no_task() {
        // The reader of the task itself, and the reader of each of its two reports — asked
        // once for the whole report and once for a bounded page of it, so the answer does not
        // depend on the paging members a poller sends.
        let mut paths = vec![(
            "DescribeThingRegistrationTask".to_string(),
            format!("/thing-registration-tasks/{task_id}"),
        )];
        for report_type in REPORT_TYPES {
            paths.push((
                format!("ListThingRegistrationTaskReports {report_type}"),
                format!("/thing-registration-tasks/{task_id}/reports?reportType={report_type}"),
            ));
            paths.push((
                format!("ListThingRegistrationTaskReports {report_type} by the page"),
                format!(
                    "/thing-registration-tasks/{task_id}/reports\
                     ?reportType={report_type}&maxResults=1"
                ),
            ));
        }

        for (operation, path) in paths {
            let case = format!("{operation} on task {task_id:?}");
            // A fresh emulator per case: the answer is about an account that holds no task,
            // so it must not depend on what another case left behind.
            let emulator = Emulator::new();
            let reply = emulator.call("GET", &path).await;
            assert_eq!(
                reply.status, 404,
                "case {case:?}: expected status 404, got {} {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_type.as_deref(),
                Some(RESOURCE_NOT_FOUND),
                "case {case:?}: expected x-amzn-errortype {RESOURCE_NOT_FOUND:?}, got {:?}",
                reply.error_type
            );
            assert_eq!(
                reply.message(),
                MISSING_TASK,
                "case {case:?}: expected message {MISSING_TASK:?} — this family's sentence \
                 carries no part of the request — got {:?}",
                reply.message()
            );
        }
    }
}

/// One request whose `taskId` is outside the bound of the type the operation binds it to.
struct OverLongTaskId {
    /// What this row is, for the assertion messages.
    case: String,
    method: &'static str,
    path: String,
    /// The id the request sent, which the clause must quote.
    rejected: String,
    /// The maximum the id broke, which the clause must name.
    maximum: usize,
}

/// Every row of the over-long table: three task planes, two bindings, and ids of several
/// lengths past each plane's own maximum.
fn over_long_task_ids() -> Vec<OverLongTaskId> {
    let mut rows = Vec::new();

    // The BULK THING PROVISIONING plane. `taskId` is an @httpLabel on all three operations
    // that address one task (`smithy_query(query="operation",operation="StopThingRegistration\
    // Task,DescribeThingRegistrationTask,ListThingRegistrationTaskReports")`), and `TaskId`
    // carries no expression, so an over-long id of any form breaks the bound alone.
    for (case, id) in [
        (
            "one character past the maximum",
            admissible_characters(TASK_ID_MAXIMUM + 1),
        ),
        (
            "far past the maximum",
            admissible_characters(TASK_ID_MAXIMUM * 5),
        ),
        (
            "an id of another form past the maximum",
            format!(
                "{}-probe.{}",
                "00000000-0000-4000-8000-000000000000", "0123456789"
            ),
        ),
    ] {
        for (operation, method, path) in [
            (
                "StopThingRegistrationTask",
                "PUT",
                format!("/thing-registration-tasks/{id}/cancel"),
            ),
            (
                "DescribeThingRegistrationTask",
                "GET",
                format!("/thing-registration-tasks/{id}"),
            ),
            (
                "ListThingRegistrationTaskReports",
                "GET",
                format!("/thing-registration-tasks/{id}/reports?reportType=RESULTS"),
            ),
        ] {
            rows.push(OverLongTaskId {
                case: format!("{operation} with {case}"),
                method,
                path,
                rejected: id.clone(),
                maximum: TASK_ID_MAXIMUM,
            });
        }
    }

    // The DEVICE DEFENDER AUDIT plane, whose `taskId` is a different type with a bound of its
    // own and an expression these characters satisfy
    // (`smithy_query(query="operation",operation="DescribeAuditTask,CancelAuditTask")`).
    let audit_id = admissible_characters(AUDIT_TASK_ID_MAXIMUM + 1);
    for (operation, method, path) in [
        (
            "DescribeAuditTask",
            "GET",
            format!("/audit/tasks/{audit_id}"),
        ),
        (
            "CancelAuditTask",
            "PUT",
            format!("/audit/tasks/{audit_id}/cancel"),
        ),
    ] {
        rows.push(OverLongTaskId {
            case: format!("{operation} with an id one character past its maximum"),
            method,
            path,
            rejected: audit_id.clone(),
            maximum: AUDIT_TASK_ID_MAXIMUM,
        });
    }

    // The MITIGATION-ACTION runs over an audit's findings, where `taskId` arrives in the
    // QUERY STRING rather than in the path and carries the largest of the three bounds
    // (`smithy_query(query="operation",operation="ListAuditMitigationActionsExecutions")`);
    // `findingId` is required too and is well formed here, so the only clause is about the
    // task id.
    let mitigation_id = admissible_characters(MITIGATION_TASK_ID_MAXIMUM + 1);
    rows.push(OverLongTaskId {
        case: "ListAuditMitigationActionsExecutions with an id past its maximum".to_string(),
        method: "GET",
        path: format!(
            "/audit/mitigationactions/executions?taskId={mitigation_id}&findingId=finding-1"
        ),
        rejected: mitigation_id,
        maximum: MITIGATION_TASK_ID_MAXIMUM,
    });

    rows
}

/// RULE: a `taskId` past the `@length` maximum of the type it is bound to is refused 400
/// `InvalidRequestException` with the standard constraint envelope, and the clause quotes the
/// id the request sent beside the bound it broke — on every operation and in every binding
/// that carries a task id.
#[tokio::test]
async fn an_over_long_task_id_is_refused_with_the_rejected_id_quoted() {
    for row in over_long_task_ids() {
        let emulator = Emulator::new();
        let reply = emulator.call(row.method, &row.path).await;
        assert_eq!(
            reply.status, 400,
            "case {:?}: expected status 400, got {} {:?}",
            row.case, reply.status, reply.body
        );
        assert_eq!(
            reply.error_type.as_deref(),
            Some(QUALIFIED_INVALID_REQUEST),
            "case {:?}: expected x-amzn-errortype {QUALIFIED_INVALID_REQUEST:?}, got {:?}",
            row.case,
            reply.error_type
        );
        let expected = format!(
            "1 validation error detected: Value '{}' at 'taskId' failed to satisfy \
             constraint: Member must have length less than or equal to {}",
            row.rejected, row.maximum
        );
        assert_eq!(
            reply.message(),
            expected,
            "case {:?}: expected message {expected:?}, got {:?}",
            row.case,
            reply.message()
        );
    }
}

/// The other side of the same decision: an id ON the maximum of its own bound draws no
/// constraint clause at all, so the refusals above are about the length the request sent and
/// not about the operations.
#[tokio::test]
async fn a_task_id_on_its_maximum_draws_no_constraint_clause() {
    let rows = [
        (
            "StopThingRegistrationTask",
            "PUT",
            format!(
                "/thing-registration-tasks/{}/cancel",
                admissible_characters(TASK_ID_MAXIMUM)
            ),
        ),
        (
            "DescribeThingRegistrationTask",
            "GET",
            format!(
                "/thing-registration-tasks/{}",
                admissible_characters(TASK_ID_MAXIMUM)
            ),
        ),
        (
            "DescribeAuditTask",
            "GET",
            format!(
                "/audit/tasks/{}",
                admissible_characters(AUDIT_TASK_ID_MAXIMUM)
            ),
        ),
        (
            "ListAuditMitigationActionsExecutions",
            "GET",
            format!(
                "/audit/mitigationactions/executions?taskId={}&findingId=finding-1",
                admissible_characters(MITIGATION_TASK_ID_MAXIMUM)
            ),
        ),
    ];

    for (case, method, path) in rows {
        let emulator = Emulator::new();
        let reply = emulator.call(method, &path).await;
        assert!(
            !reply.message().contains(" validation error"),
            "case {case:?}: expected no constraint clause, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

/// RULE: the members whose length clause states NO value still state none — the id of a task
/// is one member class of this service, not the whole `@length` class.
#[tokio::test]
async fn a_member_whose_length_clause_states_no_value_still_states_none() {
    // `UpdateCertificate$certificateId` is an @httpLabel of `length 64..64` and
    // `TransferCertificate$targetAwsAccount` an @httpQuery of `length 12..12`
    // (`smithy_query(query="operation",operation="UpdateCertificate")`,
    // `smithy_query(query="operation",operation="TransferCertificate")`), each with an
    // expression the characters below satisfy — `a` is a hexadecimal digit and the account is
    // all digits — so the only clause is the length one, in both bindings.
    let well_formed_certificate_id = "a".repeat(64);
    let rows = [
        (
            "UpdateCertificate with a certificate id past its maximum",
            "PUT",
            format!(
                "/certificates/{}?newStatus=ACTIVE",
                admissible_characters(65)
            ),
            "certificateId",
            64usize,
            admissible_characters(65),
        ),
        (
            "TransferCertificate with a target account past its maximum",
            "PATCH",
            format!(
                "/transfer-certificate/{well_formed_certificate_id}\
                 ?targetAwsAccount=1234567890123"
            ),
            "targetAwsAccount",
            12usize,
            "1234567890123".to_string(),
        ),
    ];

    for (case, method, path, member, maximum, rejected) in rows {
        let emulator = Emulator::new();
        let reply = emulator.call(method, &path).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected status 400, got {} {:?}",
            reply.status, reply.body
        );
        let expected = format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             Member must have length less than or equal to {maximum}"
        );
        assert_eq!(
            reply.message(),
            expected,
            "case {case:?}: expected message {expected:?}, got {:?}",
            reply.message()
        );
        assert!(
            !reply.message().contains(&rejected),
            "case {case:?}: expected the clause to state no value, got {:?}",
            reply.message()
        );
    }
}
