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
///
/// `pub(crate)`: the sibling suites of this test target assert on the sentence a refusal
/// carries too, so they read it through this one extractor rather than each carrying a
/// copy — as they already do for [`error_code`].
pub(crate) fn error_message(body: &serde_json::Value) -> String {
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

/// The retention a stream in the family case below is created with: a positive value
/// well inside the published 0..87600 hours, so the operations that additionally refuse
/// a stream retaining nothing are past that condition and the status is the only thing
/// left to refuse on.
const FAMILY_RETENTION: i32 = 24;

/// One write of a stored stream RECORD, as the state gate is driven over it.
struct GatedWrite {
    /// The case name every assertion of the row reports.
    case: &'static str,
    /// The request path the operation is bound to.
    path: &'static str,
    /// The members the request carries besides the stream identifier and, where the
    /// operation models one, `CurrentVersion`.
    members: serde_json::Value,
    /// Whether the operation's input models `CurrentVersion`. A row that quotes one
    /// quotes the record's LIVE token, so what refuses it cannot be the version guard.
    quotes_version: bool,
    /// Whether the row addresses the stream by `StreamARN` rather than by `StreamName`:
    /// the rule is about the record's status, not about how the request names it.
    by_arn: bool,
}

/// The implemented operations of this service that WRITE a stored stream record and
/// model `ResourceInUseException` (HTTP 400) — the family one record state has to get
/// one answer from.
///
/// The catalog is each operation whose `errors` carries that shape in
/// `smithy_query(query="operation", operation="UpdateDataRetention,UpdateStream,UpdateStreamStorageConfiguration,UpdateNotificationConfiguration,UpdateImageGenerationConfiguration,StartEdgeConfigurationUpdate")`
/// and whose subject is the stream record itself. One neighbour is deliberately outside
/// it: `TagStream`/`UntagStream` write the record's tags but model no
/// `ResourceInUseException` at all. `DeleteStream`, the one
/// member whose documented semantics differ ("marks the stream for deletion", so it is
/// served inside the creation window), is driven as the contrast at the end of the case.
///
/// Every structure a row carries satisfies its member's modeled constraints, so the
/// boundary validator passes it through to the rule under test.
fn gated_stream_writes() -> Vec<GatedWrite> {
    vec![
        GatedWrite {
            case: "a retention increase",
            path: "/updateDataRetention",
            members: serde_json::json!({
                "Operation": "INCREASE_DATA_RETENTION",
                "DataRetentionChangeInHours": 1
            }),
            quotes_version: true,
            by_arn: false,
        },
        GatedWrite {
            case: "a metadata write",
            path: "/updateStream",
            members: serde_json::json!({
                "DeviceName": "gated_device",
                "MediaType": "video/h264"
            }),
            quotes_version: true,
            by_arn: true,
        },
        GatedWrite {
            case: "a storage-tier write",
            path: "/updateStreamStorageConfiguration",
            members: serde_json::json!({
                "StreamStorageConfiguration": { "DefaultStorageTier": "WARM" }
            }),
            quotes_version: true,
            by_arn: true,
        },
        GatedWrite {
            case: "a notification-configuration write",
            path: "/updateNotificationConfiguration",
            members: serde_json::json!({
                "NotificationConfiguration": {
                    "Status": "ENABLED",
                    "DestinationConfig": {
                        "Uri": "arn:aws:sns:us-east-1:000000000000:kvs-family-gate"
                    }
                }
            }),
            quotes_version: false,
            by_arn: false,
        },
        GatedWrite {
            case: "an image-generation-configuration write",
            path: "/updateImageGenerationConfiguration",
            members: serde_json::json!({
                "ImageGenerationConfiguration": {
                    "Status": "ENABLED",
                    "ImageSelectorType": "SERVER_TIMESTAMP",
                    "DestinationConfig": {
                        "Uri": "s3://kvs-family-gate/stream",
                        "DestinationRegion": "us-east-1"
                    },
                    "SamplingInterval": 3000,
                    "Format": "JPEG"
                }
            }),
            quotes_version: false,
            by_arn: true,
        },
        GatedWrite {
            case: "an edge-configuration submission",
            path: "/startEdgeConfigurationUpdate",
            members: serde_json::json!({
                "EdgeConfig": {
                    "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/kvs-family-hub",
                    "RecorderConfig": {
                        "MediaSourceConfig": {
                            "MediaUriSecretArn":
                                "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera",
                            "MediaUriType": "RTSP_URI"
                        }
                    }
                }
            }),
            quotes_version: false,
            by_arn: false,
        },
    ]
}

/// The request one row sends: the identifier half it addresses the stream by, the live
/// `CurrentVersion` where the operation models one, and the row's own members.
fn gated_write_request(
    write: &GatedWrite,
    name: &str,
    arn: &str,
    live_version: &str,
) -> serde_json::Value {
    let mut request = if write.by_arn {
        serde_json::json!({ "StreamARN": arn })
    } else {
        serde_json::json!({ "StreamName": name })
    };
    if write.quotes_version {
        request["CurrentVersion"] = serde_json::json!(live_version);
    }
    if let (Some(target), Some(source)) = (request.as_object_mut(), write.members.as_object()) {
        for (member, value) in source {
            target.insert(member.clone(), value.clone());
        }
    }
    request
}

/// Assert `answered` is the ONE refusal a write addressed to a stream record the store
/// holds in a status other than `ACTIVE` gets: HTTP 400, the modeled
/// `ResourceInUseException`, and this service's single non-active sentence.
fn assert_in_use_refusal(
    case: &str,
    record_status: &str,
    status: u16,
    answered: &serde_json::Value,
) {
    assert_eq!(
        (
            status,
            error_code(answered).as_str(),
            error_message(answered).as_str()
        ),
        (400, "ResourceInUseException", NOT_ACTIVE_MESSAGE),
        "case {case} on a {record_status} record: expected HTTP 400 \
         ResourceInUseException {NOT_ACTIVE_MESSAGE:?}, got {status} with {answered:?}"
    );
}

/// RULE: the status of the stream record is read by EVERY operation that writes it, so
/// one record state gets one answer from the whole family: a record the store holds in
/// any status other than `ACTIVE` is the modeled `ResourceInUseException` (HTTP 400)
/// with this service's non-active sentence — the condition the shape is documented for
/// ("if the provided input StreamARN or ChannelARN is not in Active status … The
/// DescribeStream … API to determine the status of the resource") — and nothing of the
/// record moves, neither the value the write carried nor the `Version` a caller has to
/// quote for its next call. The gate is read before the version guard, so a request
/// quoting the record's live token is answered about the record's status.
///
/// The rows differ along which operation of the family the write belongs to
/// ([`gated_stream_writes`]), whether that operation's input models `CurrentVersion`,
/// and which half of the identifier pair addresses the stream; each row is driven in
/// both non-terminal statuses a stream record carries. The contrast at the end is
/// `DeleteStream`, the one member of the family whose documented semantics differ: it is
/// SERVED on a record whose creation is still under way and refused only once the
/// removal it starts is already owed, which is why the rule is stated over writes of the
/// record's stored values rather than over every operation that names a stream.
#[tokio::test]
async fn one_non_active_record_gets_the_same_refusal_from_every_write_of_it() {
    let router = harness();
    let writes = gated_stream_writes();

    // 1. Inside the creation window, one fresh record per row: the write is refused, and
    //    once the clock has settled the record the refused write is nowhere in it — the
    //    retention is the create's own and the `Version` is the token minted for it,
    //    which every accepted write of the record would have re-minted.
    let mut settled: Vec<(String, String)> = Vec::new();
    for (index, write) in writes.iter().enumerate() {
        // `StreamName`'s modeled pattern is ^[a-zA-Z0-9_.-]+$, so the row index names
        // the stream rather than the prose label.
        let name = format!("family-{index}");
        let arn = create_unsettled_stream(&router, &name, FAMILY_RETENTION).await;
        let created = stream_info(&router, &name).await;
        assert_eq!(
            created.get("Status").and_then(serde_json::Value::as_str),
            Some("CREATING"),
            "case {}: the row must drive the stream into CREATING, got {created:?}",
            write.case
        );
        let minted = created
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {}: no Version in {created:?}", write.case))
            .to_string();

        let (status, answered) = call(
            &router,
            write.path,
            gated_write_request(write, &name, &arn, &minted),
        )
        .await;
        assert_in_use_refusal(write.case, "CREATING", status, &answered);

        crate::stream_configuration::poll_until_active(&router, &name).await;
        let after = stream_info(&router, &name).await;
        assert_eq!(
            (
                after.get("Version").cloned(),
                after.get("DataRetentionInHours").cloned()
            ),
            (
                Some(serde_json::json!(minted)),
                Some(serde_json::json!(FAMILY_RETENTION))
            ),
            "case {}: a refused write must store nothing and mint no version, expected \
             Version {minted:?} and DataRetentionInHours {FAMILY_RETENTION}, got {after:?}",
            write.case
        );
        settled.push((name, arn));
    }

    // 2. The other non-terminal status, on the same records now that they are ACTIVE:
    //    `DeleteStream` marks each one, and the same write is refused again — with the
    //    whole `StreamInfo` projection, the marked status included, left as it was.
    for (write, (name, arn)) in writes.iter().zip(settled.iter()) {
        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: DeleteStream of the settled stream: expected HTTP 200, got {status} \
             with {body:?}",
            write.case
        );
        let marked = stream_info(&router, name).await;
        assert_eq!(
            marked.get("Status").and_then(serde_json::Value::as_str),
            Some("DELETING"),
            "case {}: an accepted delete marks the record DELETING, got {marked:?}",
            write.case
        );
        let live = marked
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {}: no Version in {marked:?}", write.case))
            .to_string();

        let (status, answered) = call(
            &router,
            write.path,
            gated_write_request(write, name, arn, &live),
        )
        .await;
        assert_in_use_refusal(write.case, "DELETING", status, &answered);
        let after = stream_info(&router, name).await;
        assert_eq!(
            after, marked,
            "case {}: a refused write must leave the record as it was, expected \
             {marked:?}, got {after:?}",
            write.case
        );
    }

    // 3. The contrast that bounds the rule: `DeleteStream` reads the same status and
    //    answers differently, because what it writes is the mark itself — it is served on
    //    a record whose creation the clock still owes, and only a removal already under
    //    way is the in-use refusal.
    let name = "family-delete-contrast";
    let arn = create_unsettled_stream(&router, name, FAMILY_RETENTION).await;
    let (status, body) = call(
        &router,
        "/deleteStream",
        serde_json::json!({ "StreamARN": &arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the delete of a record still being created\": expected HTTP 200, got \
         {status} with {body:?}"
    );
    let marked = stream_info(&router, name).await;
    assert_eq!(
        marked.get("Status").and_then(serde_json::Value::as_str),
        Some("DELETING"),
        "case \"the delete of a record still being created\": the accepted delete marks \
         the record DELETING, got {marked:?}"
    );
    let (status, answered) = call(
        &router,
        "/deleteStream",
        serde_json::json!({ "StreamARN": &arn }),
    )
    .await;
    assert_in_use_refusal("a second delete", "DELETING", status, &answered);
}

/// What a create is expected to do with the `DataRetentionInHours` it was handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedRetention {
    /// Accepted and stored, reported back by `DescribeStream` as this many hours.
    Stored(i64),
    /// Refused above the published ceiling, by the rule every write of the field
    /// applies, with the sentence that rule states.
    AboveTheCeiling,
    /// Refused below `DataRetentionInHours`' modelled `@range(min: 0)`, which the
    /// request walk reads ahead of the handler.
    BelowTheFloor,
}

/// Assert the store holds NO stream called `name`: a refused create persists nothing, so
/// the record it named is missing rather than present with the refused value.
async fn assert_no_such_stream(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(
        router,
        "/describeStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case}: a refused create must store nothing, but DescribeStream answered \
         {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ResourceNotFoundException",
        "case {case}: expected ResourceNotFoundException, got {body:?}"
    );
}

/// RULE: a retention a request asks a stream to carry is held to the published band
/// ("the minimum value for data retention is 0 and the maximum value is 87600") wherever
/// the service writes that field, the create that sets the first retention included — so
/// a create above the ceiling is `InvalidArgumentException` (400) and stores nothing,
/// and no stored stream ever sits outside the band `UpdateDataRetention` moves it within.
#[tokio::test]
async fn a_create_outside_the_published_retention_band_is_refused() {
    let router = harness();
    // The ceiling is the published one the crate already states for the other writer of
    // this field; the floor is the member's own modelled `@range(min: 0)`.
    let ceiling = kvs::state::MAX_DATA_RETENTION_IN_HOURS;

    // Rows differ along the size of the retention asked for: the default (the member
    // left out), each published bound, one step past each of them, and figures far
    // outside, up to the largest the modelled integer carries.
    let rows: Vec<(&str, Option<i64>, ExpectedRetention)> = vec![
        (
            "DataRetentionInHours left out of the create",
            None,
            ExpectedRetention::Stored(0),
        ),
        (
            "at the floor",
            Some(0),
            ExpectedRetention::Stored(0),
        ),
        (
            "one hour above the floor",
            Some(1),
            ExpectedRetention::Stored(1),
        ),
        (
            "a day",
            Some(24),
            ExpectedRetention::Stored(24),
        ),
        (
            "one hour below the ceiling",
            Some(ceiling - 1),
            ExpectedRetention::Stored(ceiling - 1),
        ),
        (
            "at the ceiling",
            Some(ceiling),
            ExpectedRetention::Stored(ceiling),
        ),
        (
            "one hour past the ceiling",
            Some(ceiling + 1),
            ExpectedRetention::AboveTheCeiling,
        ),
        (
            "twice the ceiling",
            Some(ceiling * 2),
            ExpectedRetention::AboveTheCeiling,
        ),
        (
            "far past the ceiling",
            Some(1_000_000),
            ExpectedRetention::AboveTheCeiling,
        ),
        (
            "the largest figure the modelled integer carries",
            Some(i64::from(i32::MAX)),
            ExpectedRetention::AboveTheCeiling,
        ),
        (
            "one hour below the floor",
            Some(-1),
            ExpectedRetention::BelowTheFloor,
        ),
    ];

    for (index, (case, requested, expected)) in rows.iter().enumerate() {
        // `StreamName`'s modelled pattern is ^[a-zA-Z0-9_.-]+$, so the row index names
        // the stream rather than the prose label.
        let name = format!("create-retention-{index}");
        let mut body = serde_json::json!({ "StreamName": &name });
        if let Some(hours) = requested {
            body["DataRetentionInHours"] = serde_json::json!(hours);
        }
        let (status, answered) = call(&router, "/createStream", body).await;

        match expected {
            ExpectedRetention::Stored(hours) => {
                assert_eq!(
                    status, 200,
                    "case {case}: expected HTTP 200, got {status} with {answered:?}"
                );
                let stored = retention(&router, &name).await;
                assert_eq!(
                    stored, *hours,
                    "case {case}: expected DataRetentionInHours {hours}, got {stored}"
                );
            }
            ExpectedRetention::AboveTheCeiling => {
                assert_eq!(
                    status, 400,
                    "case {case}: expected HTTP 400, got {status} with {answered:?}"
                );
                assert_eq!(
                    error_code(&answered),
                    "InvalidArgumentException",
                    "case {case}: expected InvalidArgumentException, got {answered:?}"
                );
                let hours = requested.expect("a row past the ceiling names a retention");
                let stated = format!(
                    "The desired data retention cannot be more than {ceiling}. Requested \
                     data retention: {hours}"
                );
                let actual = error_message(&answered);
                assert_eq!(
                    actual, stated,
                    "case {case}: expected Message {stated:?}, got {actual:?}"
                );
                assert_no_such_stream(&router, case, &name).await;
            }
            ExpectedRetention::BelowTheFloor => {
                assert_eq!(
                    status, 400,
                    "case {case}: expected HTTP 400, got {status} with {answered:?}"
                );
                assert_eq!(
                    error_code(&answered),
                    "InvalidArgumentException",
                    "case {case}: expected InvalidArgumentException, got {answered:?}"
                );
                // The floor is a modelled constraint on a scalar member, so the refusal
                // is the counted validation envelope the request walk states.
                let actual = error_message(&answered);
                assert!(
                    actual.starts_with("1 validation error detected: "),
                    "case {case}: expected the counted validation envelope, got {actual:?}"
                );
                assert_no_such_stream(&router, case, &name).await;
            }
        }
    }
}

/// RULE: the band holds over a stream's whole life — a create is served at the ceiling,
/// and the next increase of that same stream is refused, so the retention a create
/// accepted is one the update rule can still reason about.
#[tokio::test]
async fn a_stream_created_at_the_ceiling_can_be_moved_no_higher() {
    let router = harness();
    let ceiling = kvs::state::MAX_DATA_RETENTION_IN_HOURS;
    let name = "create-at-the-ceiling";
    create_stream(
        &router,
        name,
        i32::try_from(ceiling).expect("the published ceiling is a modelled integer"),
    )
    .await;

    let current = version(&router, name).await;
    let (status, body) = call(
        &router,
        "/updateDataRetention",
        serde_json::json!({
            "StreamName": name,
            "CurrentVersion": current,
            "Operation": "INCREASE_DATA_RETENTION",
            "DataRetentionChangeInHours": 1,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"an increase from the ceiling\": expected HTTP 400, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidArgumentException",
        "case \"an increase from the ceiling\": expected InvalidArgumentException, got {body:?}"
    );
    // One rule, one clause: both writers of the field name the same bound.
    let actual = error_message(&body);
    assert!(
        actual.starts_with(&format!(
            "The desired data retention cannot be more than {ceiling}."
        )),
        "case \"an increase from the ceiling\": expected the shared ceiling clause, got \
         {actual:?}"
    );
    let stored = retention(&router, name).await;
    assert_eq!(
        stored, ceiling,
        "case \"an increase from the ceiling\": expected the retention left at {ceiling}, \
         got {stored}"
    );
}
