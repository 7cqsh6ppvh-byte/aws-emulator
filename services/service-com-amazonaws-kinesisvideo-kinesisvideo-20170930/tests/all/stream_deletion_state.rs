// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage for the stream DELETION state model:
//! `DeleteStream` marking a stream for deletion, `DescribeStream` projecting the
//! marked record, and the refusal a delete gets when the stream it names is not
//! `ACTIVE` or is held by the channel↔stream media-storage mapping.
//!
//! RULE under test: `DeleteStream` "marks the stream for deletion" rather than
//! removing it, so the record keeps every member it had and only its `Status` moves,
//! to `DELETING`, until the clock owes its removal; a delete addressed to a stream
//! whose removal is ALREADY under way is the modeled `ResourceInUseException`
//! (HTTP 400), and `ResourceNotFoundException` (HTTP 404) is reserved for an
//! identifier no stored stream answers to.
//!
//! The second rule, at the end of this file: neither side of the one-to-one
//! channel↔stream media-storage mapping is deletable while that mapping is in place, so
//! a delete naming a stream a signaling channel's `ENABLED` configuration points at is
//! the same `ResourceInUseException`, and the caller disables the configuration first.
//!
//! The companion rule — that a stream whose creation the service has acknowledged is
//! deletable straight away, inside its creation window — is the sibling
//! `stream_record_state_model` suite's.
//!
//! Every case drives the real request walk (route -> deserialize -> validate ->
//! handle -> serialize) through `MultiServiceRouter::dispatch`, so a response here
//! is the same bytes a client on the socket would see.
//!
//! The router harness and the request/error helpers are the ones the sibling
//! `stream_data_retention` and `stream_lifecycle` suites already own — all three are
//! modules of this crate's single `tests/all.rs` target, so they are shared rather
//! than copied.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::stream_configuration::{poll_until_active, poll_until_removed};
use crate::stream_data_retention::{call, error_code, harness};
use crate::stream_lifecycle::{wait_for_activation, wait_for_deletion};

/// The `Message` of a failure body.
fn error_message(body: &serde_json::Value) -> String {
    body.get("Message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// `DescribeStream` for `name`, as (status, `StreamInfo`-or-body). Unlike the
/// retention suite's reader this one does NOT assert success: the cases below assert
/// the refusals too.
async fn describe(router: &MultiServiceRouter, name: &str) -> (u16, serde_json::Value) {
    let (status, body) = call(
        router,
        "/describeStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    let projected = body.get("StreamInfo").cloned().unwrap_or(body);
    (status, projected)
}

/// An ARN of the modeled `ResourceARN` form naming a stream this store never held.
const ABSENT_STREAM_ARN: &str =
    "arn:aws:kinesisvideo:us-east-1:000000000000:stream/never-created/1700000000000";

/// A delete marks the stream for deletion: `DescribeStream` keeps answering 200 with
/// the SAME record, `Status` moved to `DELETING` and every other member — including
/// `Version` — carried over, until the removal falls due and the stream is gone.
///
/// The rows differ along what the rule generalises over: which optional members the
/// stream carries, and the size and form of each (`DataRetentionInHours` at its
/// documented minimum 0, at a middling value, and at the published maximum 87600).
#[tokio::test]
async fn a_delete_marks_the_stream_for_deletion_and_describe_projects_the_marked_record() {
    let router = harness();

    let rows: Vec<(&str, serde_json::Value)> = vec![
        (
            "only the required name",
            serde_json::json!({ "StreamName": "mark-bare" }),
        ),
        (
            "device, media type and the documented minimum retention",
            serde_json::json!({
                "StreamName": "mark.min", "DeviceName": "device_01",
                "MediaType": "video/h264", "DataRetentionInHours": 0
            }),
        ),
        (
            "a caller-chosen key and a middling retention",
            serde_json::json!({
                "StreamName": "mark-keyed", "DataRetentionInHours": 25,
                "KmsKeyId": "arn:aws:kms:us-east-1:000000000000:key/abcd-1234"
            }),
        ),
        (
            "every optional member, retention at the published maximum",
            serde_json::json!({
                "StreamName": "mark-full", "DeviceName": "d", "MediaType": "video/h264,audio/aac",
                "KmsKeyId": "arn:aws:kms:us-east-1:000000000000:key/ffff-9999",
                "DataRetentionInHours": 87_600
            }),
        ),
    ];

    // Create every row first, then wait out the activation span once: a delete is
    // only accepted for an `ACTIVE` stream.
    for (case, request) in &rows {
        let (status, body) = call(&router, "/createStream", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStream failed with {body:?}"
        );
    }
    wait_for_activation();

    for (case, request) in &rows {
        let name = request
            .get("StreamName")
            .and_then(serde_json::Value::as_str)
            .expect("each row names its stream")
            .to_string();

        let (status, before) = describe(&router, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStream before the delete: got {status} with {before:?}"
        );
        assert_eq!(
            before.get("Status").and_then(serde_json::Value::as_str),
            Some("ACTIVE"),
            "case {case:?}: the row must be ACTIVE before the delete, got {before:?}"
        );
        let arn = before
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {before:?}"))
            .to_string();

        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStream of an ACTIVE stream: got {status} with {body:?}"
        );

        // The marked record, member for member: only `Status` moved.
        let mut expected = before.clone();
        expected["Status"] = serde_json::json!("DELETING");
        let (status, after) = describe(&router, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a stream marked for deletion stays describable, got {status} \
             with {after:?}"
        );
        assert_eq!(
            after, expected,
            "case {case:?}: expected {expected:?}, got {after:?}"
        );

        // Reading it again changes nothing: the removal is owed to the clock, not to
        // whoever polls.
        let (status, polled) = describe(&router, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a second poll inside the deletion span, got {status} with {polled:?}"
        );
        assert_eq!(
            polled, after,
            "case {case:?}: polling must not change the record, expected {after:?}, got \
             {polled:?}"
        );
    }

    // Once the deletion falls due, every marked stream is gone — through the name and
    // through the ARN alike.
    wait_for_deletion();
    for (case, request) in &rows {
        let name = request
            .get("StreamName")
            .and_then(serde_json::Value::as_str)
            .expect("each row names its stream");
        let (status, body) = describe(&router, name).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a removed stream must not describe, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: got {body:?}"
        );
    }

    let (status, body) = call(&router, "/listStreams", serde_json::json!({})).await;
    assert_eq!(status, 200, "ListStreams after every removal: {body:?}");
    assert_eq!(
        body.get("StreamInfoList")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(0),
        "ListStreams must report no removed stream: {body:?}"
    );
}

/// A delete addressed to a stream whose removal is already under way is refused as in
/// use (HTTP 400, `ResourceInUseException`, "The requested stream is not active."),
/// whatever `CurrentVersion` it carries, and the stream it named is left as it was.
/// An identifier no stored stream answers to is the other refusal: HTTP 404,
/// `ResourceNotFoundException`.
///
/// The rows differ along the `CurrentVersion` the second delete carries (the stored
/// one, a stale one, none): none of the three gets past the state of the record.
#[tokio::test]
async fn deleting_a_stream_whose_removal_is_under_way_is_refused_as_in_use() {
    /// What the service says when the stream a delete names is not `ACTIVE`.
    const NOT_ACTIVE: &str = "The requested stream is not active.";

    let router = harness();

    // Each row: the case, the status the stream is in when the delete lands, and
    // whether the request carries the stored version, a stale one, or none.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Guard {
        Stored,
        Stale,
        None,
    }
    let rows: Vec<(&str, &str, Guard)> = vec![
        (
            "deleting, with the stored version",
            "DELETING",
            Guard::Stored,
        ),
        ("deleting, with a stale version", "DELETING", Guard::Stale),
        ("deleting, with no version", "DELETING", Guard::None),
    ];

    // The streams the `DELETING` rows need are created together, so ONE activation
    // wait serves all of them, and each is then marked by an accepted delete (which
    // itself requires `ACTIVE`). The `gate-removed` stream of the absence rows below
    // rides the same wait.
    for (index, (case, status_when_deleted, _)) in rows.iter().enumerate() {
        if *status_when_deleted != "DELETING" {
            continue;
        }
        let (status, body) = call(
            &router,
            "/createStream",
            serde_json::json!({ "StreamName": format!("gate-{index}") }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStream failed with {body:?}"
        );
    }
    let removed_arn = {
        let (status, body) = call(
            &router,
            "/createStream",
            serde_json::json!({ "StreamName": "gate-removed" }),
        )
        .await;
        assert_eq!(status, 200, "CreateStream for the removal row: {body:?}");
        body.get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .expect("CreateStream returns a StreamARN")
            .to_string()
    };
    wait_for_activation();
    for (index, (case, status_when_deleted, _)) in rows.iter().enumerate() {
        if *status_when_deleted != "DELETING" {
            continue;
        }
        let name = format!("gate-{index}");
        let (_, info) = describe(&router, &name).await;
        let arn = info
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {info:?}"))
            .to_string();
        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first delete must be accepted, got {status} with {body:?}"
        );
    }

    for (index, (case, status_when_deleted, guard)) in rows.iter().enumerate() {
        let name = format!("gate-{index}");
        let (_, info) = describe(&router, &name).await;
        assert_eq!(
            info.get("Status").and_then(serde_json::Value::as_str),
            Some(*status_when_deleted),
            "case {case:?}: the row must be {status_when_deleted} when the delete lands, got \
             {info:?}"
        );
        let arn = info
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {info:?}"))
            .to_string();
        let stored_version = info
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no Version in {info:?}"))
            .to_string();

        let mut request = serde_json::json!({ "StreamARN": arn });
        match guard {
            // A stale version inside `Version`'s modeled `@length` 1..64 and
            // `^[a-zA-Z0-9]+$` pattern, so the boundary validator passes it through.
            Guard::Stale => request["CurrentVersion"] = serde_json::json!("stale1"),
            Guard::Stored => request["CurrentVersion"] = serde_json::json!(stored_version),
            Guard::None => {}
        }
        let (status, body) = call(&router, "/deleteStream", request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceInUseException",
            "case {case:?}: got {body:?}"
        );
        assert_eq!(
            error_message(&body),
            NOT_ACTIVE,
            "case {case:?}: got {body:?}"
        );

        // The refused delete changed nothing a later caller sees.
        let (status, after) = describe(&router, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the named stream must still describe, got {status} with {after:?}"
        );
        assert_eq!(
            after, info,
            "case {case:?}: a refused delete must leave the record as it was, expected \
             {info:?}, got {after:?}"
        );
    }

    // The other refusal: an identifier no stored stream answers to. The rows are the
    // two shapes of absence — never created, and removed once its deletion fell due —
    // each refused with the missing-resource error, not the in-use one.
    let (status, body) = call(
        &router,
        "/deleteStream",
        serde_json::json!({ "StreamARN": removed_arn.clone() }),
    )
    .await;
    assert_eq!(status, 200, "the removal row's delete: {body:?}");
    wait_for_deletion();

    for (case, absent) in [
        ("a stream that was never created", ABSENT_STREAM_ARN),
        ("a stream whose removal has fallen due", removed_arn.as_str()),
    ] {
        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": absent }),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: got {body:?}"
        );
    }
}

// --- the media-storage mapping interlock -------------------------------------------

/// How often [`poll_until_channel_active`] looks again. Short enough that a case does
/// not sit on a settled channel, and nothing is asserted about it.
const CHANNEL_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How long [`poll_until_channel_active`] keeps looking before it gives up. Generous on
/// purpose: the activation span is not what these cases assert, only a bound a hung
/// store trips.
const CHANNEL_ACTIVATION_DEADLINE: Duration = Duration::from_secs(60);

/// What the service answers a `DeleteStream` the media-storage mapping blocks: the
/// stream-shaped companion of the channel delete's "Disable MediaStorageConfiguration to
/// delete the channel". Spelled out here rather than read from the crate, so the WORDING
/// is what these cases assert.
const DISABLE_TO_DELETE_STREAM: &str = "Disable MediaStorageConfiguration to delete the stream";

/// Create the stream `name` retaining `retention` hours of data, and return its
/// `StreamARN`. The caller polls for the activation.
async fn create_retaining_stream(router: &MultiServiceRouter, name: &str, retention: i64) -> String {
    let (status, body) = call(
        router,
        "/createStream",
        serde_json::json!({ "StreamName": name, "DataRetentionInHours": retention }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case create stream {name:?}: expected HTTP 200, got {status} with {body:?}"
    );
    body.get("StreamARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("case create stream {name:?}: no StreamARN in {body:?}"))
        .to_string()
}

/// Create the signaling channel `name` and return its `ChannelARN`. The caller polls for
/// the activation.
async fn create_channel(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(
        router,
        "/createSignalingChannel",
        serde_json::json!({ "ChannelName": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case create channel {name:?}: expected HTTP 200, got {status} with {body:?}"
    );
    body.get("ChannelARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("case create channel {name:?}: no ChannelARN in {body:?}"))
        .to_string()
}

/// Look at `DescribeSignalingChannel` until `name` reports `ACTIVE`, the one status a
/// media-storage write is served in — the channel-shaped companion of
/// [`poll_until_active`].
///
/// The CONDITION is what a case waits on, not a stretch of the clock, so a loaded host
/// only takes longer rather than failing; the deadline is a hung-store bound, not a
/// timing assertion.
async fn poll_until_channel_active(router: &MultiServiceRouter, name: &str) {
    let deadline = Instant::now() + CHANNEL_ACTIVATION_DEADLINE;
    loop {
        let (_, body) = call(
            router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        let status = body
            .get("ChannelInfo")
            .and_then(|info| info.get("ChannelStatus"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status == "ACTIVE" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "channel {name:?} never reached ACTIVE: last status {status:?} in {body:?}"
        );
        tokio::time::sleep(CHANNEL_POLL_INTERVAL).await;
    }
}

/// Look at `DescribeSignalingChannel` until the store no longer holds `name`, i.e. until
/// the read is the missing-resource refusal: the channel's delete is asynchronous, so the
/// record it marked `DELETING` disappears when the clock owes it. The channel-shaped
/// companion of [`poll_until_removed`], under the same rule as
/// [`poll_until_channel_active`].
async fn poll_until_channel_removed(router: &MultiServiceRouter, name: &str) {
    let deadline = Instant::now() + CHANNEL_ACTIVATION_DEADLINE;
    loop {
        let (status, body) = call(
            router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        if (status, error_code(&body).as_str()) == (404, "ResourceNotFoundException") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "channel {name:?} was never removed: the last read answered {status} with {body:?}"
        );
        tokio::time::sleep(CHANNEL_POLL_INTERVAL).await;
    }
}

/// Write `configuration` as the channel's media-storage configuration.
async fn put_media_storage(
    router: &MultiServiceRouter,
    channel_arn: &str,
    configuration: serde_json::Value,
) -> (u16, serde_json::Value) {
    call(
        router,
        "/updateMediaStorageConfiguration",
        serde_json::json!({
            "ChannelARN": channel_arn,
            "MediaStorageConfiguration": configuration
        }),
    )
    .await
}

/// The channel's stored `MediaStorageConfiguration`, as
/// `DescribeMediaStorageConfiguration` reports it.
async fn media_storage_configuration(
    router: &MultiServiceRouter,
    channel_arn: &str,
) -> serde_json::Value {
    let (status, body) = call(
        router,
        "/describeMediaStorageConfiguration",
        serde_json::json!({ "ChannelARN": channel_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case read the media-storage configuration: expected HTTP 200, got {status} with \
         {body:?}"
    );
    body.get("MediaStorageConfiguration")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

/// The ARNs `DescribeMappedResourceConfiguration` reports for the stream — the other
/// projection of the same mapping.
async fn mapped_resource_arns(router: &MultiServiceRouter, stream_arn: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "/describeMappedResourceConfiguration",
        serde_json::json!({ "StreamARN": stream_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case read the mapped resources: expected HTTP 200, got {status} with {body:?}"
    );
    body.get("MappedResourceConfigurationList")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("ARN").and_then(serde_json::Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Which `CurrentVersion` a delete quotes, which the mapping gate runs ahead of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quoted {
    None,
    Stored,
    Stale,
}

/// RULE: the channel↔stream media-storage mapping is held in ONE place — a signaling
/// channel's `ENABLED` configuration naming the stream its media is stored in — and
/// neither side of it is deletable while it is in place, so a delete naming a MAPPED
/// stream is the modeled `ResourceInUseException` (HTTP 400) and leaves the stream, the
/// mapping and both projections of the mapping exactly as they were.
///
/// The rows differ along what the rule generalises over: how much data the mapped stream
/// retains (one hour, a middling day, the published maximum of 87600 hours) and which
/// `CurrentVersion` the delete quotes (none, the stored one, a stale one) — the mapping
/// is read before the version guard, as it is on the channel's side of the same mapping.
#[tokio::test]
async fn deleting_a_stream_a_channel_stores_its_media_in_is_refused_as_in_use() {
    let router = harness();

    // (case, the hours the mapped stream retains, the version the delete quotes)
    let rows: Vec<(&str, i64, Quoted)> = vec![
        ("one hour of retention, no version quoted", 1, Quoted::None),
        (
            "a day of retention, the stored version quoted",
            24,
            Quoted::Stored,
        ),
        (
            "the published maximum retention, a stale version quoted",
            87_600,
            Quoted::Stale,
        ),
    ];

    // Every row's pair is created first and then polled: a mapping is written only
    // between an ACTIVE channel and an ACTIVE stream.
    let mut pairs: Vec<(String, String, String, String)> = Vec::new();
    for (index, (_, retention, _)) in rows.iter().enumerate() {
        let stream_name = format!("mapped-stream-{index}");
        let channel_name = format!("mapped-channel-{index}");
        let stream_arn = create_retaining_stream(&router, &stream_name, *retention).await;
        let channel_arn = create_channel(&router, &channel_name).await;
        pairs.push((stream_name, stream_arn, channel_name, channel_arn));
    }
    for (stream_name, _, channel_name, _) in &pairs {
        poll_until_active(&router, stream_name).await;
        poll_until_channel_active(&router, channel_name).await;
    }

    for (index, (case, _, quoted)) in rows.iter().enumerate() {
        let (stream_name, stream_arn, _, channel_arn) = &pairs[index];

        let (status, body) = put_media_storage(
            &router,
            channel_arn,
            serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the mapping the row starts from must be written, got {status} \
             with {body:?}"
        );

        let (status, before) = describe(&router, stream_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the mapped stream must describe, got {status} with {before:?}"
        );
        let stored_version = before
            .get("Version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no Version in {before:?}"))
            .to_string();

        let mut request = serde_json::json!({ "StreamARN": stream_arn });
        match quoted {
            // A stale token inside `Version`'s modeled `@length` 1..64 and
            // `^[a-zA-Z0-9]+$` pattern, so the boundary validator passes it through.
            Quoted::Stale => request["CurrentVersion"] = serde_json::json!("stale1"),
            Quoted::Stored => request["CurrentVersion"] = serde_json::json!(stored_version),
            Quoted::None => {}
        }
        let (status, body) = call(&router, "/deleteStream", request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceInUseException",
            "case {case:?}: got {body:?}"
        );
        assert_eq!(
            error_message(&body),
            DISABLE_TO_DELETE_STREAM,
            "case {case:?}: got {body:?}"
        );

        // The refused delete changed nothing a later caller sees: not the stream, and
        // not either side of the one mapping.
        let (status, after) = describe(&router, stream_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the named stream must still describe, got {status} with {after:?}"
        );
        assert_eq!(
            after, before,
            "case {case:?}: a refused delete must leave the record as it was, expected \
             {before:?}, got {after:?}"
        );
        let mapped = mapped_resource_arns(&router, stream_arn).await;
        assert_eq!(
            mapped,
            vec![channel_arn.clone()],
            "case {case:?}: the stream side of the mapping must still report the channel, \
             expected {:?}, got {mapped:?}",
            vec![channel_arn.clone()]
        );
        let configuration = media_storage_configuration(&router, channel_arn).await;
        let expected = serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn });
        assert_eq!(
            configuration, expected,
            "case {case:?}: the channel side of the mapping must still report the stream, \
             expected {expected:?}, got {configuration:?}"
        );
    }
}

/// RULE, the other half: the interlock is held by the MAPPING rather than by the
/// existence of a channel, so a stream no channel's enabled configuration points at is
/// deleted on the spot — and once the channel disables that configuration the stream it
/// named becomes deletable, is removed when the clock owes it, and leaves nothing
/// pointing at it, so the channel the mapping was held on deletes too.
///
/// The rows differ along what the rule generalises over: whether a mapping was ever
/// written, and the size of the retention the stream carries.
#[tokio::test]
async fn a_stream_is_deletable_once_no_channel_maps_it() {
    let router = harness();

    // (case, the hours the stream retains, whether a channel maps it before the delete)
    let rows: Vec<(&str, i64, bool)> = vec![
        ("a stream no channel ever mapped", 24, false),
        ("a mapped stream, the configuration disabled first", 1, true),
        (
            "the published maximum retention, mapped then disabled",
            87_600,
            true,
        ),
    ];

    let mut pairs: Vec<(String, String, String, String)> = Vec::new();
    for (index, (_, retention, _)) in rows.iter().enumerate() {
        let stream_name = format!("released-stream-{index}");
        let channel_name = format!("released-channel-{index}");
        let stream_arn = create_retaining_stream(&router, &stream_name, *retention).await;
        let channel_arn = create_channel(&router, &channel_name).await;
        pairs.push((stream_name, stream_arn, channel_name, channel_arn));
    }
    for (stream_name, _, channel_name, _) in &pairs {
        poll_until_active(&router, stream_name).await;
        poll_until_channel_active(&router, channel_name).await;
    }

    for (index, (case, _, mapped_first)) in rows.iter().enumerate() {
        let (stream_name, stream_arn, channel_name, channel_arn) = &pairs[index];

        if *mapped_first {
            let (status, body) = put_media_storage(
                &router,
                channel_arn,
                serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the mapping must be written, got {status} with {body:?}"
            );

            // While it holds, the delete is refused — the row's starting point.
            let (status, body) = call(
                &router,
                "/deleteStream",
                serde_json::json!({ "StreamARN": stream_arn }),
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ResourceInUseException"),
                "case {case:?}: a mapped stream must not delete, got {status} with {body:?}"
            );

            // Disabling the configuration drops the mapping, and both projections of it
            // say so: no `StreamARN` on the channel's side, no channel on the stream's.
            let (status, body) = put_media_storage(
                &router,
                channel_arn,
                serde_json::json!({ "Status": "DISABLED" }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the configuration must disable, got {status} with {body:?}"
            );
            let configuration = media_storage_configuration(&router, channel_arn).await;
            assert_eq!(
                configuration.get("Status"),
                Some(&serde_json::json!("DISABLED")),
                "case {case:?}: expected a DISABLED configuration, got {configuration:?}"
            );
            assert!(
                configuration
                    .get("StreamARN")
                    .is_none_or(serde_json::Value::is_null),
                "case {case:?}: a disabled configuration names no stream, got \
                 {configuration:?}"
            );
            let mapped = mapped_resource_arns(&router, stream_arn).await;
            assert!(
                mapped.is_empty(),
                "case {case:?}: expected no mapped resource, got {mapped:?}"
            );
        }

        // With nothing holding the mapping, the delete is served and the record is marked
        // rather than removed, as every other accepted delete is.
        let (status, body) = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": stream_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an unmapped stream must delete, got {status} with {body:?}"
        );
        let (status, marked) = describe(&router, stream_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a marked stream stays describable, got {status} with {marked:?}"
        );
        assert_eq!(
            marked.get("Status").and_then(serde_json::Value::as_str),
            Some("DELETING"),
            "case {case:?}: expected DELETING, got {marked:?}"
        );

        // The removal falls due, and nothing is left pointing at the stream: the channel
        // of a mapped row is deletable, which the sibling interlock refuses while a
        // configuration is still ENABLED.
        poll_until_removed(&router, stream_name).await;
        let (status, body) = call(
            &router,
            "/deleteSignalingChannel",
            serde_json::json!({ "ChannelARN": channel_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the channel must delete once it maps nothing, got {status} with \
             {body:?}"
        );
        // The channel's delete is asynchronous too, so its removal is the clock's and the
        // record is read until that falls due.
        poll_until_channel_removed(&router, channel_name).await;
        let (status, body) = call(
            &router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": channel_name }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a removed channel must not describe, got {status} with {body:?}"
        );
    }
}
