// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage for `UpdateDataRetention`.
//!
//! Every case drives the real request walk (route -> deserialize -> validate ->
//! handle -> serialize) through [`MultiServiceRouter::dispatch`], and reads the
//! result back through `DescribeStream`, so what is asserted is the STORED
//! retention rather than the update's own answer.
//!
//! The rule under test: the operation "Increases or decreases the stream's data
//! retention period by the value that you specify", so the stored retention is
//! its current value moved by that delta, bounded by the published 0..87600
//! hours, and only for a caller quoting the stream's current version — and only
//! while the record is `ACTIVE`, the one status a write of a stored stream is
//! served in.
//!
//! The harness below, and the helpers around it, are this crate's ONE copy for
//! the retention rule: the sibling `stream_data_retention_projection` suite —
//! which covers what the `StreamInfo` readers project once a CHAIN of updates has
//! been accepted — reuses them rather than carrying a second copy.

use std::sync::Arc;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use smithy_server_runtime::MultiServiceRouter;

/// The emulator endpoint every case addresses.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// A router carrying only this service, over its own engine, with request
/// authentication off so a case can send an unsigned-but-scoped request.
pub(crate) fn harness() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(kvs::EmulatedService::new(engine));
    router
}

/// POST one restJson1 call and return its status and parsed JSON body.
pub(crate) async fn call(
    router: &MultiServiceRouter,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{ENDPOINT_HOST}{path}"))
        .header("host", ENDPOINT_HOST)
        .header("content-type", "application/json")
        // The SigV4 credential scope routes the request and names its region;
        // the signature itself is not checked here.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/kinesisvideo/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, parsed)
}

/// The wire error code of a failure body (`__type`), with any Smithy namespace
/// stripped.
pub(crate) fn error_code(body: &serde_json::Value) -> String {
    body.get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .rsplit('#')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Create `name` with `retention` hours of data retention, and wait until the record
/// reports `ACTIVE`.
///
/// `CreateStream` is "an asynchronous operation", so the record it acknowledges reports
/// the non-terminal `CREATING` until the clock owes it `ACTIVE`, and a WRITE of the
/// stored stream — the retention among them — is served in `ACTIVE` only. Every caller
/// of this helper updates the stream it created, so the wait belongs here: the CONDITION
/// is polled for ([`crate::stream_configuration::poll_until_active`]), never a stretch
/// of the clock.
pub(crate) async fn create_stream(router: &MultiServiceRouter, name: &str, retention: i32) {
    let (status, body) = call(
        router,
        "/createStream",
        serde_json::json!({ "StreamName": name, "DataRetentionInHours": retention }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case create {name:?}: expected HTTP 200, got {status} with {body:?}"
    );
    crate::stream_configuration::poll_until_active(router, name).await;
}

/// The stream's `StreamInfo`.
pub(crate) async fn stream_info(router: &MultiServiceRouter, name: &str) -> serde_json::Value {
    let (status, body) = call(
        router,
        "/describeStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case describe {name:?}: expected HTTP 200, got {status} with {body:?}"
    );
    body.get("StreamInfo")
        .cloned()
        .unwrap_or_else(|| panic!("case describe {name:?}: no StreamInfo in {body:?}"))
}

/// The stream's current `Version`.
pub(crate) async fn version(router: &MultiServiceRouter, name: &str) -> String {
    let info = stream_info(router, name).await;
    info.get("Version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("case version {name:?}: no Version in {info:?}"))
        .to_string()
}

/// The stream's stored retention, as `DescribeStream` projects it.
pub(crate) async fn retention(router: &MultiServiceRouter, name: &str) -> i64 {
    let info = stream_info(router, name).await;
    info.get("DataRetentionInHours")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_else(|| panic!("case retention {name:?}: no DataRetentionInHours in {info:?}"))
}

/// RULE: an accepted `UpdateDataRetention` leaves the stream carrying its
/// previous retention moved by the requested delta, in the direction the
/// `Operation` names, and `DescribeStream` reports that value.
#[tokio::test]
async fn an_accepted_update_moves_the_stored_retention_by_the_delta() {
    let router = harness();

    // Rows differ along the created retention, the direction and the magnitude,
    // including the smallest delta the model allows (`@range` min 1) and a
    // result back at zero.
    let cases: Vec<(&str, i32, &str, i32, i64)> = vec![
        ("zero up by one", 0, "INCREASE_DATA_RETENTION", 1, 1),
        ("zero up by a day", 0, "INCREASE_DATA_RETENTION", 24, 24),
        ("one up by 24", 1, "INCREASE_DATA_RETENTION", 24, 25),
        ("48 down by 24", 48, "DECREASE_DATA_RETENTION", 24, 24),
        ("five down to zero", 5, "DECREASE_DATA_RETENTION", 5, 0),
        (
            "one up to the maximum",
            87_599,
            "INCREASE_DATA_RETENTION",
            1,
            87_600,
        ),
    ];

    for (case, initial, operation, change, expected) in cases {
        let name = format!("retention-{initial}-{operation}-{change}");
        create_stream(&router, &name, initial).await;
        let before = version(&router, &name).await;
        let (status, body) = call(
            &router,
            "/updateDataRetention",
            serde_json::json!({
                "StreamName": &name,
                "CurrentVersion": before,
                "Operation": operation,
                "DataRetentionChangeInHours": change,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200, got {status} with {body:?}"
        );
        let stored = retention(&router, &name).await;
        assert_eq!(
            stored, expected,
            "case {case}: expected DataRetentionInHours {expected}, got {stored}"
        );
        // "When you update a stream, Kinesis Video Streams assigns a new version
        // number", so the version the next caller must quote is a fresh one.
        let after = version(&router, &name).await;
        assert_ne!(
            after, before,
            "case {case}: expected a new Version, still {after:?}"
        );
    }
}

/// RULE: a delta that would take the retention outside the published range
/// ("the minimum value for data retention is 0 and the maximum value is 87600")
/// is `InvalidArgumentException` (400) and the stored retention does not move.
#[tokio::test]
async fn a_result_outside_the_published_range_is_refused() {
    let router = harness();

    // Rows sit at each published bound and one step past it.
    let cases: Vec<(&str, i32, &str, i32, u16)> = vec![
        ("at the floor", 0, "DECREASE_DATA_RETENTION", 1, 400),
        ("one above the floor", 1, "DECREASE_DATA_RETENTION", 1, 200),
        ("past the floor", 5, "DECREASE_DATA_RETENTION", 6, 400),
        ("at the ceiling", 87_600, "INCREASE_DATA_RETENTION", 1, 400),
        (
            "one below the ceiling",
            87_599,
            "INCREASE_DATA_RETENTION",
            1,
            200,
        ),
        (
            "far past the ceiling",
            1,
            "INCREASE_DATA_RETENTION",
            87_600,
            400,
        ),
    ];

    for (case, initial, operation, change, expected_status) in cases {
        let name = format!("bounds-{initial}-{operation}-{change}");
        create_stream(&router, &name, initial).await;
        let current = version(&router, &name).await;
        let (status, body) = call(
            &router,
            "/updateDataRetention",
            serde_json::json!({
                "StreamName": &name,
                "CurrentVersion": current,
                "Operation": operation,
                "DataRetentionChangeInHours": change,
            }),
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {case}: expected HTTP {expected_status}, got {status} with {body:?}"
        );
        let stored = retention(&router, &name).await;
        if expected_status == 200 {
            assert_ne!(
                stored, i64::from(initial),
                "case {case}: an accepted update must move the retention off {initial}"
            );
        } else {
            assert_eq!(
                error_code(&body),
                "InvalidArgumentException",
                "case {case}: expected InvalidArgumentException, got {body:?}"
            );
            assert_eq!(
                stored,
                i64::from(initial),
                "case {case}: a refused update must leave the retention at {initial}, got {stored}"
            );
        }
    }
}

/// RULE: the identifier and version guards every stream mutation carries — a
/// stream that is not there is 404, a stale `CurrentVersion` is
/// `VersionMismatchException` (400), and neither moves the stored retention.
#[tokio::test]
async fn the_identifier_and_version_guards_leave_the_record_untouched() {
    let router = harness();
    let name = "guarded-stream";
    create_stream(&router, name, 10).await;
    let current = version(&router, name).await;

    // (the case, the addressing and version members, the status and error code)
    let cases: Vec<(&str, serde_json::Value, u16, &str)> = vec![
        (
            "an unknown StreamName",
            serde_json::json!({ "StreamName": "absent-stream", "CurrentVersion": &current }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an unknown StreamARN",
            serde_json::json!({
                "StreamARN": "arn:aws:kinesisvideo:us-east-1:000000000000:stream/absent/1761000000",
                "CurrentVersion": &current,
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "no identifier at all",
            serde_json::json!({ "CurrentVersion": &current }),
            400,
            "InvalidArgumentException",
        ),
        (
            "a version the stream never carried",
            serde_json::json!({ "StreamName": name, "CurrentVersion": "notthisversion1" }),
            400,
            "VersionMismatchException",
        ),
    ];

    for (case, members, expected_status, expected_code) in cases {
        let body = {
            let mut object = members.as_object().cloned().expect("an object of members");
            object.insert(
                "Operation".to_string(),
                serde_json::json!("INCREASE_DATA_RETENTION"),
            );
            object.insert("DataRetentionChangeInHours".to_string(), serde_json::json!(1));
            serde_json::Value::Object(object)
        };
        let (status, answered) = call(&router, "/updateDataRetention", body).await;
        assert_eq!(
            status, expected_status,
            "case {case}: expected HTTP {expected_status}, got {status} with {answered:?}"
        );
        assert_eq!(
            error_code(&answered),
            expected_code,
            "case {case}: expected {expected_code}, got {answered:?}"
        );
        let stored = retention(&router, name).await;
        assert_eq!(
            stored, 10,
            "case {case}: a refused update must leave the retention at 10, got {stored}"
        );
    }
}

/// What this service answers when a write addresses a stream the store holds in a
/// status other than `ACTIVE`, from [`kvs::state::STREAM_NOT_ACTIVE_MESSAGE`]. Spelled
/// out so the assertion is on the bytes a client reads.
const NOT_ACTIVE_MESSAGE: &str = "The requested stream is not active.";

/// The `Message` member of a refusal body.
fn error_message(body: &serde_json::Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create `name` with `retention` hours and answer its `StreamARN` WITHOUT waiting for
/// the record to settle: the answer comes back inside the creation window, which is one
/// of the two statuses a write of the stored stream is refused in.
async fn create_unsettled_stream(
    router: &MultiServiceRouter,
    name: &str,
    retention: i32,
) -> String {
    let (status, body) = call(
        router,
        "/createStream",
        serde_json::json!({ "StreamName": name, "DataRetentionInHours": retention }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case create {name:?}: expected HTTP 200, got {status} with {body:?}"
    );
    body.get("StreamARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("case create {name:?}: no StreamARN in {body:?}"))
        .to_string()
}

/// Which non-terminal status a row drives the stream into before it moves the retention.
#[derive(Debug, Clone, Copy)]
enum NotActive {
    /// Inside the creation window: `CreateStream` is "an asynchronous operation", so the
    /// record reports `CREATING` until the clock owes it `ACTIVE`.
    Creating,
    /// After `DeleteStream`, which "marks the stream for deletion": the record reports
    /// `DELETING` while the clock owes its removal from the store.
    Deleting,
}

/// RULE: moving a stream's retention is a WRITE of the stored stream, so it is served
/// only while the record is `ACTIVE`; a stream the store holds in any other status is
/// the modeled `ResourceInUseException` (HTTP 400) carrying this service's non-active
/// sentence, and nothing of the record moves — neither the retention nor the `Version` a
/// caller has to quote. That status is the condition the model documents the error for
/// ("if the provided input StreamARN or ChannelARN is not in Active status … The
/// DescribeStream … API to determine the status of the resource").
///
/// The rows differ along which non-terminal status the stream is in, the direction and
/// magnitude of the change (including one whose result would also fall outside the
/// published 0..87600 hours, and one at each published bound), how the stream is
/// addressed (`StreamName`, `StreamARN`), and whether the version quoted is the live one
/// or one the stream never carried — the state gate is read BEFORE the version guard and
/// before the bounds, as `DeleteStream`'s is.
#[tokio::test]
async fn a_retention_update_to_a_stream_that_is_not_active_is_refused_as_in_use() {
    let router = harness();

    // (case, the status driven into, the created retention, the operation, the change,
    //  addressed by ARN, a stale `CurrentVersion`)
    let rows: Vec<(&str, NotActive, i32, &str, i32, bool, bool)> = vec![
        (
            "a creation the clock has not settled, increased by name",
            NotActive::Creating,
            10,
            "INCREASE_DATA_RETENTION",
            1,
            false,
            false,
        ),
        (
            "a creation the clock has not settled, decreased by ARN",
            NotActive::Creating,
            48,
            "DECREASE_DATA_RETENTION",
            24,
            true,
            false,
        ),
        (
            "a creation the clock has not settled, a result below the published floor",
            NotActive::Creating,
            0,
            "DECREASE_DATA_RETENTION",
            1,
            false,
            false,
        ),
        (
            "a creation the clock has not settled, with a version it never carried",
            NotActive::Creating,
            24,
            "INCREASE_DATA_RETENTION",
            1,
            true,
            true,
        ),
        (
            "a removal already under way, increased by ARN",
            NotActive::Deleting,
            0,
            "INCREASE_DATA_RETENTION",
            87_600,
            true,
            false,
        ),
        (
            "a removal already under way, decreased to the published floor by name",
            NotActive::Deleting,
            24,
            "DECREASE_DATA_RETENTION",
            24,
            false,
            false,
        ),
        (
            "a removal already under way, at the published ceiling",
            NotActive::Deleting,
            87_600,
            "INCREASE_DATA_RETENTION",
            1,
            false,
            false,
        ),
    ];

    for (index, (case, not_active, initial, operation, change, by_arn, stale)) in
        rows.into_iter().enumerate()
    {
        // `StreamName`'s modeled pattern is ^[a-zA-Z0-9_.-]+$, so the row index names
        // the stream rather than the prose label.
        let name = format!("not-active-{index}");
        let arn = create_unsettled_stream(&router, &name, initial).await;
        if matches!(not_active, NotActive::Deleting) {
            // The delete that marks the record is served on the ACTIVE stream, so the
            // row waits for the CONDITION first and then marks it.
            crate::stream_configuration::poll_until_active(&router, &name).await;
            let (status, body) = call(
                &router,
                "/deleteStream",
                serde_json::json!({ "StreamARN": &arn }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case}: DeleteStream of the ACTIVE stream: expected HTTP 200, got \
                 {status} with {body:?}"
            );
        }

        let before = stream_info(&router, &name).await;
        let expected_status = match not_active {
            NotActive::Creating => "CREATING",
            NotActive::Deleting => "DELETING",
        };
        assert_eq!(
            before.get("Status").and_then(serde_json::Value::as_str),
            Some(expected_status),
            "case {case}: the row must drive the stream into {expected_status}, got \
             {before:?}"
        );
        let live = before
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case}: no Version in {before:?}"))
            .to_string();

        let mut members = serde_json::Map::new();
        if by_arn {
            members.insert("StreamARN".to_string(), serde_json::json!(&arn));
        } else {
            members.insert("StreamName".to_string(), serde_json::json!(&name));
        }
        members.insert(
            "CurrentVersion".to_string(),
            serde_json::json!(if stale { "notthisversion1" } else { live.as_str() }),
        );
        members.insert("Operation".to_string(), serde_json::json!(operation));
        members.insert(
            "DataRetentionChangeInHours".to_string(),
            serde_json::json!(change),
        );
        let (status, answered) = call(
            &router,
            "/updateDataRetention",
            serde_json::Value::Object(members),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} with {answered:?}"
        );
        assert_eq!(
            error_code(&answered),
            "ResourceInUseException",
            "case {case}: expected ResourceInUseException, got {answered:?}"
        );
        let actual = error_message(&answered);
        assert_eq!(
            actual, NOT_ACTIVE_MESSAGE,
            "case {case}: expected Message {NOT_ACTIVE_MESSAGE:?}, got {actual:?}"
        );

        // The refusal wrote nothing: the retention the record carries, and the version a
        // caller has to quote, are the ones it had before the call.
        let after = stream_info(&router, &name).await;
        assert_eq!(
            (
                after.get("DataRetentionInHours").cloned(),
                after.get("Version").cloned()
            ),
            (
                before.get("DataRetentionInHours").cloned(),
                Some(serde_json::json!(live))
            ),
            "case {case}: a refused update must leave the record as it was, expected \
             {before:?}, got {after:?}"
        );
    }
}

/// RULE: the gate is on the stream's STATUS alone — the very request a stream refuses
/// inside its creation window is served, byte for byte, once the clock has settled the
/// record into `ACTIVE`, and the refusal minted no version in between.
#[tokio::test]
async fn the_update_a_creating_stream_refuses_is_served_once_the_record_settles() {
    let router = harness();
    let name = "settles-then-serves";
    create_unsettled_stream(&router, name, 10).await;
    let quoted = version(&router, name).await;
    let request = serde_json::json!({
        "StreamName": name,
        "CurrentVersion": &quoted,
        "Operation": "INCREASE_DATA_RETENTION",
        "DataRetentionChangeInHours": 24,
    });

    let (status, answered) = call(&router, "/updateDataRetention", request.clone()).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ResourceInUseException"),
        "case inside the creation window: expected HTTP 400 ResourceInUseException, got \
         {status} with {answered:?}"
    );
    let stored = retention(&router, name).await;
    assert_eq!(
        stored, 10,
        "case inside the creation window: a refused update must leave the retention at \
         10, got {stored}"
    );

    crate::stream_configuration::poll_until_active(&router, name).await;
    let settled = version(&router, name).await;
    assert_eq!(
        settled, quoted,
        "case once settled: a refused update must mint no version, expected \
         {quoted:?}, got {settled:?}"
    );

    let (status, answered) = call(&router, "/updateDataRetention", request).await;
    assert_eq!(
        status, 200,
        "case once settled: the same request must be served, got {status} with {answered:?}"
    );
    let stored = retention(&router, name).await;
    assert_eq!(
        stored, 34,
        "case once settled: expected DataRetentionInHours 34, got {stored}"
    );
}

/// What this service answers when a write addresses a stream the store does NOT hold,
/// from [`kvs::state::STREAM_NOT_FOUND_MESSAGE`] — the refusal of a record that is gone,
/// as against [`NOT_ACTIVE_MESSAGE`], the refusal of one that is there in a status a
/// write is not served in. Spelled out so the assertion is on the bytes a client reads.
const NOT_FOUND_MESSAGE: &str = "The requested stream is not found or not active.";

/// One retention request, addressed as the row says and quoting `quoted` as the
/// `CurrentVersion`, so a row sends the SAME request at each point of the record's life.
fn retention_request(
    name: &str,
    arn: &str,
    by_arn: bool,
    operation: &str,
    change: i32,
    quoted: &str,
) -> serde_json::Value {
    let mut request = if by_arn {
        serde_json::json!({ "StreamARN": arn })
    } else {
        serde_json::json!({ "StreamName": name })
    };
    request["CurrentVersion"] = serde_json::json!(quoted);
    request["Operation"] = serde_json::json!(operation);
    request["DataRetentionChangeInHours"] = serde_json::json!(change);
    request
}

/// RULE: a retention write is answered about the state of the record it names at the
/// moment it arrives — a record the store still HOLDS, in a status a write is not served
/// in, is the modeled `ResourceInUseException` (HTTP 400) with this service's non-active
/// sentence and nothing of the record moves, neither the retention nor the `Version` a
/// caller has to quote, while a record the store no longer holds is the modeled
/// `ResourceNotFoundException` (HTTP 404) with the missing-stream sentence. So a write
/// whose record is on its way out is REFUSED rather than accepted and then dropped with
/// the record, and the removal the delete owed is neither postponed nor cancelled by the
/// refusals that land while it is owed.
///
/// What the sibling cases above do not cover, and this one does: the SEQUENCE a marked
/// record goes through — repeated writes while the removal is owed, and then the same
/// request once the store has dropped the record, where the refusal changes from the
/// in-use one to the missing-resource one. The rows differ along the retention the
/// stream carries (including the published bounds), the direction and magnitude of the
/// change, how the stream is addressed (`StreamName`, `StreamARN`) and how many writes
/// land while the removal is owed.
#[tokio::test]
async fn a_retention_write_to_a_record_on_its_way_out_is_refused_and_then_not_found() {
    let router = harness();

    // (case, the created retention, the operation, the change, addressed by ARN, how
    //  many writes land while the removal is owed)
    let rows: Vec<(&str, i32, &str, i32, bool, usize)> = vec![
        (
            "the smallest change the model allows, from the published floor, by name",
            0,
            "INCREASE_DATA_RETENTION",
            1,
            false,
            1,
        ),
        (
            "a day added, by ARN, with several writes while the removal is owed",
            10,
            "INCREASE_DATA_RETENTION",
            24,
            true,
            3,
        ),
        (
            "a decrease back to the published floor, by name",
            24,
            "DECREASE_DATA_RETENTION",
            24,
            false,
            2,
        ),
        (
            "a step onto the published ceiling, by ARN",
            87_599,
            "INCREASE_DATA_RETENTION",
            1,
            true,
            1,
        ),
    ];

    for (index, (case, initial, operation, change, by_arn, marked_writes)) in
        rows.into_iter().enumerate()
    {
        // `StreamName`'s modeled pattern is ^[a-zA-Z0-9_.-]+$, so the row index names the
        // stream rather than the prose label.
        let name = format!("lifetime-{index}");
        let arn = create_unsettled_stream(&router, &name, initial).await;

        // SETUP, not the rule under test: the record is given a retention the store
        // really accepted, through a write served in the one status that serves it, so
        // what the refusals below must not move is a stored value rather than the
        // create's own.
        crate::stream_configuration::poll_until_active(&router, &name).await;
        let quoted = version(&router, &name).await;
        let (status, answered) = call(
            &router,
            "/updateDataRetention",
            retention_request(&name, &arn, by_arn, operation, change, &quoted),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: the seeding write of the ACTIVE stream: expected HTTP 200, got \
             {status} with {answered:?}"
        );
        let expected = match operation {
            "INCREASE_DATA_RETENTION" => i64::from(initial) + i64::from(change),
            _ => i64::from(initial) - i64::from(change),
        };
        let stored = retention(&router, &name).await;
        assert_eq!(
            stored, expected,
            "case {case}: the seeding write: expected DataRetentionInHours {expected}, \
             got {stored}"
        );

        // 1. Once the delete has marked the record: the write is the in-use refusal,
        //    however many times it is sent, and it moves neither the retention nor the
        //    version the caller's pending delete read.
        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": &arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: DeleteStream of the settled stream: expected HTTP 200, got \
             {status} with {body:?}"
        );
        let marked = stream_info(&router, &name).await;
        assert_eq!(
            marked.get("Status").and_then(serde_json::Value::as_str),
            Some("DELETING"),
            "case {case}: an accepted delete marks the record DELETING, got {marked:?}"
        );
        let live = marked
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case}: no Version in {marked:?}"))
            .to_string();
        let marked_request = retention_request(&name, &arn, by_arn, operation, change, &live);

        for attempt in 0..marked_writes {
            let (status, answered) =
                call(&router, "/updateDataRetention", marked_request.clone()).await;
            assert_eq!(
                (
                    status,
                    error_code(&answered).as_str(),
                    error_message(&answered).as_str()
                ),
                (400, "ResourceInUseException", NOT_ACTIVE_MESSAGE),
                "case {case}: write {attempt} while the removal is owed: expected HTTP \
                 400 ResourceInUseException {NOT_ACTIVE_MESSAGE:?}, got {status} with \
                 {answered:?}"
            );
            let after = stream_info(&router, &name).await;
            assert_eq!(
                (
                    after.get("DataRetentionInHours").cloned(),
                    after.get("Version").cloned()
                ),
                (
                    marked.get("DataRetentionInHours").cloned(),
                    Some(serde_json::json!(live))
                ),
                "case {case}: write {attempt} while the removal is owed: a refused write \
                 must leave the record as it was, expected {marked:?}, got {after:?}"
            );
        }

        // 2. Once the removal the delete owed falls due — which the refusals above
        //    neither postponed nor cancelled — the SAME request is the missing-resource
        //    refusal, so a write the store had accepted would have gone with the record.
        crate::stream_configuration::poll_until_removed(&router, &name).await;
        let (status, answered) = call(&router, "/updateDataRetention", marked_request).await;
        assert_eq!(
            (
                status,
                error_code(&answered).as_str(),
                error_message(&answered).as_str()
            ),
            (404, "ResourceNotFoundException", NOT_FOUND_MESSAGE),
            "case {case}: once the record is gone: expected HTTP 404 \
             ResourceNotFoundException {NOT_FOUND_MESSAGE:?}, got {status} with \
             {answered:?}"
        );
    }
}
