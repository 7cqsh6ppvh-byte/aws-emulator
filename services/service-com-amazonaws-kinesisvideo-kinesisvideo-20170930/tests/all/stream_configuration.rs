// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage for the stream-CONFIGURATION slice of Kinesis Video
//! Streams: `DescribeStreamStorageConfiguration`, `DescribeNotificationConfiguration`,
//! `DescribeImageGenerationConfiguration`, `DescribeMappedResourceConfiguration` and
//! `DescribeEdgeConfiguration`, together with the three updates that write the state
//! they report (`UpdateNotificationConfiguration`,
//! `UpdateImageGenerationConfiguration`, `UpdateMediaStorageConfiguration`),
//! `StartEdgeConfigurationUpdate`, `DeleteEdgeConfiguration` and
//! `ListEdgeAgentConfigurations`, which reports the stored edge configurations of one hub
//! device.
//!
//! Every case drives the real request walk (route -> deserialize -> validate ->
//! handle -> serialize) through [`MultiServiceRouter::dispatch`], so a response here
//! is the same bytes a client on the socket would see — including the `restJson1`
//! error envelope (`Content-Type: application/json` plus `x-amzn-errortype`) every
//! failure has to carry.
//!
//! The harness mirrors the one in the sibling suites of this crate (each test target
//! module owns its own, since none of them is importable from another).
//!
//! Where a modeled `@pattern` has to be proved, the test feeds the generated value
//! BACK IN through an input member carrying that same pattern (`StreamARN`,
//! `ChannelARN`, `NextToken`). The boundary validator is then the oracle for the
//! pattern, instead of this file re-implementing one.
//!
//! The STATE gate the configuration writers apply — a write is served only while the
//! stream it addresses is `ACTIVE`, and is the modeled `ResourceInUseException` in
//! every other status — is pinned by the cases at the end of this file.

use std::sync::Arc;
use std::time::Duration;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use smithy_server_runtime::MultiServiceRouter;

/// A router carrying only this service, over its own engine, with request
/// authentication off so a case can send an unsigned-but-scoped request.
fn harness() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(kvs::EmulatedService::new(engine));
    router
}

/// The emulator endpoint every case addresses.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The `Content-Type` `restJson1` answers with, success or failure.
const JSON_CONTENT_TYPE: &str = "application/json";

/// One answer from the router: HTTP status, the parsed JSON body, and the two response
/// headers the `restJson1` error envelope is made of.
struct Answer {
    status: u16,
    body: serde_json::Value,
    content_type: String,
    error_type: String,
}

impl Answer {
    /// The wire error code of a failure body (`__type`), with any Smithy namespace
    /// stripped.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .rsplit('#')
            .next()
            .unwrap_or("")
            .to_string()
    }

    /// The member `name` of the response body, or `None` when it is absent or null —
    /// the two renderings of "this stream carries no such configuration".
    fn member(&self, name: &str) -> Option<&serde_json::Value> {
        self.body
            .get(name)
            .filter(|value| !value.is_null())
    }

    /// Whether `name` reached the wire as JSON `null`: the form a member the service
    /// has no value for takes, as distinct from an ABSENT key — the distinction an SDK
    /// caller branching on an unconfigured stream reads.
    fn reports_null(&self, name: &str) -> bool {
        self.body.get(name).is_some_and(serde_json::Value::is_null)
    }

    /// The `Message` of a failure body, which is part of the refusal a caller reads.
    fn message(&self) -> String {
        self.body
            .get("Message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

/// POST one restJson1 call to `path`.
async fn call(router: &MultiServiceRouter, path: &str, body: serde_json::Value) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{ENDPOINT_HOST}{path}"))
        .header("host", ENDPOINT_HOST)
        .header("content-type", JSON_CONTENT_TYPE)
        // The SigV4 credential scope is what routes the request to this service and
        // names its region; the signature itself is not checked here.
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
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let content_type = header("content-type");
    let error_type = header("x-amzn-errortype");
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    };
    Answer {
        status,
        body,
        content_type,
        error_type,
    }
}

/// Create a stream named `name` with `extra` merged into the request, and return its
/// `StreamARN`.
async fn create_stream(router: &MultiServiceRouter, name: &str, extra: serde_json::Value) -> String {
    let mut request = serde_json::json!({ "StreamName": name });
    if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let answer = call(router, "/createStream", request).await;
    assert_eq!(
        answer.status, 200,
        "case {name:?}: CreateStream failed with {:?}",
        answer.body
    );
    answer
        .body
        .get("StreamARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "case {name:?}: CreateStream returned no StreamARN: {:?}",
                answer.body
            )
        })
        .to_string()
}

/// Create a signaling channel named `name` and return its `ChannelARN`.
async fn create_channel(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call(
        router,
        "/createSignalingChannel",
        serde_json::json!({ "ChannelName": name }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {name:?}: CreateSignalingChannel failed with {:?}",
        answer.body
    );
    answer
        .body
        .get("ChannelARN")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "case {name:?}: CreateSignalingChannel returned no ChannelARN: {:?}",
                answer.body
            )
        })
        .to_string()
}

/// An ARN in the same account and region as `real`, naming a stream nothing created.
///
/// Built from a minted ARN rather than written out, so it satisfies `ResourceARN`'s
/// modeled `@pattern` by construction — the boundary validator refuses one that does
/// not, before any handler runs.
fn absent_stream_arn(real: &str) -> String {
    let (prefix, _) = real
        .split_once(":stream/")
        .unwrap_or_else(|| panic!("a minted StreamARN names a stream resource: {real:?}"));
    format!("{prefix}:stream/absent-stream/1700000000000")
}

/// Wait out [`kvs::state::STREAM_ACTIVATION_SPAN`] and
/// [`kvs::state::CHANNEL_ACTIVATION_SPAN`] so the clock owes every freshly created
/// stream and channel its move to `ACTIVE`.
fn wait_for_activation() {
    let span = kvs::state::STREAM_ACTIVATION_SPAN.max(kvs::state::CHANNEL_ACTIVATION_SPAN);
    std::thread::sleep(span + Duration::from_millis(150));
}

/// The `Status` a stream has to be in for a configuration WRITE to be served, from
/// [`kvs::state::STATUS_ACTIVE`] via `smithy_query(query="shape", shape="Status")`.
const ACTIVE: &str = "ACTIVE";

/// How often [`poll_until_active`] looks again. Short enough that a case does not sit
/// on a settled stream, and nothing is asserted about it.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How long [`poll_until_active`] keeps looking before it gives up. Generous on
/// purpose: it is not the span under test, only a bound that a hung store trips.
const ACTIVATION_DEADLINE: Duration = Duration::from_secs(60);

/// Look at `DescribeStream` until `name` reports [`ACTIVE`]. Shared with the sibling
/// suites of this test target, whose own writes are served in that status only.
///
/// The CONDITION is what a case waits on, not a stretch of the clock, so a loaded host
/// only takes longer rather than failing; the deadline is a hung-store bound, not a
/// timing assertion.
pub(crate) async fn poll_until_active(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVATION_DEADLINE;
    loop {
        let answer = call(
            router,
            "/describeStream",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        let status = answer
            .body
            .get("StreamInfo")
            .and_then(|info| info.get("Status"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status == ACTIVE {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "stream {name:?} never reached {ACTIVE}: last status {status:?} in {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// How long [`poll_until_removed`] keeps looking before it gives up, under the same rule
/// as [`ACTIVATION_DEADLINE`]: the removal's own span is not what a case asserts, only
/// that the removal falls due at all.
const REMOVAL_DEADLINE: Duration = Duration::from_secs(60);

/// Look at `DescribeStream` until the store no longer holds `name`, i.e. until the read
/// is the missing-resource refusal. The companion of [`poll_until_active`], shared with
/// the sibling suites of this test target for the same reason.
///
/// The CONDITION is what a case waits on, not a stretch of the clock, so a loaded host
/// only takes longer rather than failing; the deadline is a hung-store bound, not a
/// timing assertion.
pub(crate) async fn poll_until_removed(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + REMOVAL_DEADLINE;
    loop {
        let answer = call(
            router,
            "/describeStream",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        if (answer.status, answer.error_code().as_str()) == (404, "ResourceNotFoundException") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "stream {name:?} was never removed: the last read answered {} with {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The five configuration reads this suite covers, as request paths.
const CONFIGURATION_READ_PATHS: &[&str] = &[
    "/describeStreamStorageConfiguration",
    "/describeNotificationConfiguration",
    "/describeImageGenerationConfiguration",
    "/describeMappedResourceConfiguration",
    "/describeEdgeConfiguration",
];

/// RULE: a request that violates a modelled constraint is refused with HTTP 400 whose
/// message is the framework's validation envelope, naming the member path and the
/// requirement that member failed, so the caller can fix the request from the message
/// alone. The CODE is the one the stack fronting the operation states a refusal with (this
/// crate's `service::refusal_envelope`): the generic validation one for the
/// stream-addressed operations, this service's modelled `InvalidArgumentException` for the
/// rest.
///
/// The rows differ along which constraint class the request violates (enum value set,
/// `@range`, `@pattern`, `@length`), which operation carries it, and which stack fronts
/// that operation, since the envelope is a property of the stack rather than of one
/// constraint.
#[tokio::test]
async fn a_constraint_violation_is_refused_as_an_invalid_argument() {
    let router = harness();

    // A `StreamName` of 300 characters: past `StreamName`'s modeled `@length` maximum
    // of 256, while still satisfying its `@pattern`, so the length is the one
    // constraint the request violates.
    let over_long_name = "n".repeat(300);

    // (case, path, request, the member the clause names, the requirement, the code the
    // stack fronting that operation refuses with)
    let cases: Vec<(&str, &str, serde_json::Value, &str, &str, &str)> = vec![
        (
            "a ComparisonOperator outside the enum value set",
            "/listStreams",
            serde_json::json!({
                "StreamNameCondition": {
                    "ComparisonOperator": "ENDS_WITH",
                    "ComparisonValue": "demo"
                }
            }),
            "streamNameCondition.comparisonOperator",
            "Member must satisfy enum value set: [BEGINS_WITH]",
            "InvalidArgumentException",
        ),
        (
            "a MaxResults below the modeled range",
            "/listStreams",
            serde_json::json!({ "MaxResults": 0 }),
            "maxResults",
            "Member must have value greater than or equal to 1",
            "InvalidArgumentException",
        ),
        (
            "a StreamARN that is not an ARN at all",
            "/describeStreamStorageConfiguration",
            serde_json::json!({ "StreamARN": "not-an-arn" }),
            "streamARN",
            "Member must satisfy regular expression pattern:",
            "ValidationException",
        ),
        (
            "a StreamName past the modeled length",
            "/describeNotificationConfiguration",
            serde_json::json!({ "StreamName": over_long_name }),
            "streamName",
            "Member must have length less than or equal to 256",
            "ValidationException",
        ),
    ];

    for (case, path, request, member, requirement, code) in &cases {
        let answer = call(&router, path, request.clone()).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            *code,
            "case {case:?}: got {:?}",
            answer.body
        );
        let message = answer
            .body
            .get("Message")
            .or_else(|| answer.body.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let expected_clause =
            format!("at '{member}' failed to satisfy constraint: {requirement}");
        assert!(
            message.starts_with("1 validation error detected: ")
                && message.contains(&expected_clause),
            "case {case:?}: expected one validation error stating {expected_clause:?}, got {message:?}"
        );
    }
}

/// RULE: a configuration read reports the configuration the addressed stream actually
/// holds, so a stream nobody has configured answers 200 with that configuration's
/// "unconfigured" shape — the member on the wire as JSON `null`, an empty list, or the
/// stored default of a `@required` member — and only the edge configuration, whose
/// absence the model gives its own error, answers 404.
///
/// The rows differ along what the rule generalises over: which members the create named,
/// and the value of the one configuration a create can set. The storage tiers are
/// `DefaultStorageTier`'s whole value set from
/// `smithy_query(query="shape", shape="DefaultStorageTier")` (`HOT`, `WARM`); the issue
/// cited only `HOT`.
#[tokio::test]
async fn a_fresh_stream_reports_the_unconfigured_shape_of_every_configuration() {
    let router = harness();

    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        ("no storage configuration named", serde_json::json!({}), "HOT"),
        (
            "the HOT tier named explicitly",
            serde_json::json!({ "StreamStorageConfiguration": { "DefaultStorageTier": "HOT" } }),
            "HOT",
        ),
        (
            "the WARM tier named explicitly",
            serde_json::json!({ "StreamStorageConfiguration": { "DefaultStorageTier": "WARM" } }),
            "WARM",
        ),
        (
            "retention and a media type named, no storage configuration",
            serde_json::json!({ "DataRetentionInHours": 24, "MediaType": "video/h264" }),
            "HOT",
        ),
    ];

    for (index, (case, extra, expected_tier)) in cases.iter().enumerate() {
        let name = format!("fresh-stream-{index}");
        let arn = create_stream(&router, &name, extra.clone()).await;

        // Storage: `DefaultStorageTier` is `@required`, so the answer carries the tier
        // the create named, or the default when it named none.
        for identifier in [
            serde_json::json!({ "StreamName": name }),
            serde_json::json!({ "StreamARN": arn }),
        ] {
            let answer = call(
                &router,
                "/describeStreamStorageConfiguration",
                identifier.clone(),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} via {identifier:?}: expected 200, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.content_type, JSON_CONTENT_TYPE,
                "case {case:?} via {identifier:?}: expected Content-Type {JSON_CONTENT_TYPE}, got {:?}",
                answer.content_type
            );
            assert_eq!(
                answer.body.get("StreamName").and_then(serde_json::Value::as_str),
                Some(name.as_str()),
                "case {case:?} via {identifier:?}: expected StreamName {name:?}, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.body.get("StreamARN").and_then(serde_json::Value::as_str),
                Some(arn.as_str()),
                "case {case:?} via {identifier:?}: expected StreamARN {arn:?}, got {:?}",
                answer.body
            );
            assert_eq!(
                answer
                    .body
                    .pointer("/StreamStorageConfiguration/DefaultStorageTier")
                    .and_then(serde_json::Value::as_str),
                Some(*expected_tier),
                "case {case:?} via {identifier:?}: expected DefaultStorageTier {expected_tier:?}, got {:?}",
                answer.body
            );
        }

        // Notification and image generation: a stream nobody configured reports NO
        // structure, which is a 200 with the member absent.
        for (path, member) in [
            (
                "/describeNotificationConfiguration",
                "NotificationConfiguration",
            ),
            (
                "/describeImageGenerationConfiguration",
                "ImageGenerationConfiguration",
            ),
        ] {
            let answer = call(&router, path, serde_json::json!({ "StreamName": name })).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} on {path}: expected 200, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.content_type, JSON_CONTENT_TYPE,
                "case {case:?} on {path}: expected Content-Type {JSON_CONTENT_TYPE}, got {:?}",
                answer.content_type
            );
            assert!(
                answer.reports_null(member),
                "case {case:?} on {path}: expected {member} to reach the wire as null, got {:?}",
                answer.body
            );
        }

        // Mapped resources: nothing is mapped to a fresh stream, which is an EMPTY
        // list and no token, not a failure.
        let answer = call(
            &router,
            "/describeMappedResourceConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} on /describeMappedResourceConfiguration: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer
                .body
                .get("MappedResourceConfigurationList")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(0),
            "case {case:?}: expected an empty MappedResourceConfigurationList, got {:?}",
            answer.body
        );
        assert!(
            answer.reports_null("NextToken"),
            "case {case:?}: expected NextToken as null on the only page, got {:?}",
            answer.body
        );

        // Edge: its absence is the one the model gives its own 404 error for, which is
        // what lets a client tell "no edge configuration" from "no such stream".
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 404,
            "case {case:?} on /describeEdgeConfiguration: expected 404, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "StreamEdgeConfigurationNotFoundException",
            "case {case:?} on /describeEdgeConfiguration: got {:?}",
            answer.body
        );
        assert_eq!(
            answer.error_type, "StreamEdgeConfigurationNotFoundException",
            "case {case:?}: expected x-amzn-errortype to name the modeled error, got {:?}",
            answer.error_type
        );
        assert_eq!(
            answer.content_type, JSON_CONTENT_TYPE,
            "case {case:?}: expected Content-Type {JSON_CONTENT_TYPE}, got {:?}",
            answer.content_type
        );
    }
}

/// RULE: every configuration read resolves the `StreamName`/`StreamARN` pair by the one
/// rule — either identifier names the record, neither is a bad argument (400), a pair
/// naming two records is a bad argument, and a well-formed identifier for no stored
/// stream is `ResourceNotFoundException` (404) — and renders the failure in the
/// `restJson1` envelope.
///
/// The rows differ along which identifier form the request carries; the columns are the
/// five reads, so the rule is asserted on each of them rather than on one.
#[tokio::test]
async fn a_configuration_read_refuses_an_unknown_or_contradictory_stream_identifier() {
    let router = harness();

    let first = create_stream(&router, "configured-stream", serde_json::json!({})).await;
    let second = create_stream(&router, "other-stream", serde_json::json!({})).await;
    let absent = absent_stream_arn(&first);

    let cases: Vec<(&str, serde_json::Value, u16, &str)> = vec![
        (
            "a stream name nothing created",
            serde_json::json!({ "StreamName": "no-such-stream" }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a well-formed ARN nothing created",
            serde_json::json!({ "StreamARN": absent }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "neither identifier",
            serde_json::json!({}),
            400,
            "InvalidArgumentException",
        ),
        (
            "a name and an ARN naming different streams",
            serde_json::json!({ "StreamName": "configured-stream", "StreamARN": second }),
            400,
            "InvalidArgumentException",
        ),
    ];

    for path in CONFIGURATION_READ_PATHS {
        for (case, request, expected_status, expected_code) in &cases {
            let answer = call(&router, path, request.clone()).await;
            assert_eq!(
                answer.status, *expected_status,
                "case {case:?} on {path}: expected {expected_status}, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                *expected_code,
                "case {case:?} on {path}: expected {expected_code}, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.error_type, *expected_code,
                "case {case:?} on {path}: expected x-amzn-errortype {expected_code}, got {:?}",
                answer.error_type
            );
            assert_eq!(
                answer.content_type, JSON_CONTENT_TYPE,
                "case {case:?} on {path}: expected Content-Type {JSON_CONTENT_TYPE}, got {:?}",
                answer.content_type
            );
            assert!(
                answer
                    .body
                    .get("Message")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|message| !message.is_empty()),
                "case {case:?} on {path}: expected a non-empty Message, got {:?}",
                answer.body
            );
        }
    }

    // The stream that DOES exist is unaffected by the refusals above: the reads are
    // reporting operations.
    let answer = call(
        &router,
        "/describeStreamStorageConfiguration",
        serde_json::json!({ "StreamARN": first }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "the stored stream still reads back: got {} {:?}",
        answer.status, answer.body
    );
}

/// RULE: a configuration the caller writes is reported back unchanged by its read, and a
/// write carrying no structure deletes it, so the read reports it absent again.
///
/// The rows differ along the configuration's status, the form of its destination URI and
/// which optional members it carries. `ConfigurationStatus`, `ImageSelectorType` and
/// `Format` are covered across the rows from their whole modeled value sets
/// (`smithy_query(query="shape", shape="ConfigurationStatus")` — `ENABLED`, `DISABLED`;
/// `ImageSelectorType` — `SERVER_TIMESTAMP`, `PRODUCER_TIMESTAMP`; `Format` — `JPEG`,
/// `PNG`).
#[tokio::test]
async fn a_written_configuration_reads_back_and_a_cleared_one_reads_absent() {
    let router = harness();
    let name = "configured-stream";
    create_stream(
        &router,
        name,
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    // A configuration write is served only while the stream is `ACTIVE`, so the rows
    // below start from the status a freshly created stream reaches once the clock owes
    // it (the refusal in every other status is
    // `a_configuration_write_to_a_stream_that_is_not_active_is_refused_as_in_use`).
    poll_until_active(&router, name).await;
    struct Case {
        case: &'static str,
        update_path: &'static str,
        read_path: &'static str,
        member: &'static str,
        configuration: serde_json::Value,
    }

    let cases = vec![
        Case {
            case: "an enabled notification configuration delivering to an SNS topic",
            update_path: "/updateNotificationConfiguration",
            read_path: "/describeNotificationConfiguration",
            member: "NotificationConfiguration",
            configuration: serde_json::json!({
                "Status": "ENABLED",
                "DestinationConfig": {
                    "Uri": "arn:aws:sns:us-east-1:000000000000:kvs-fragment-notifications"
                }
            }),
        },
        Case {
            case: "a disabled notification configuration delivering to an HTTPS endpoint",
            update_path: "/updateNotificationConfiguration",
            read_path: "/describeNotificationConfiguration",
            member: "NotificationConfiguration",
            configuration: serde_json::json!({
                "Status": "DISABLED",
                "DestinationConfig": { "Uri": "https://example.test/fragments" }
            }),
        },
        Case {
            case: "an enabled image generation configuration with every optional member",
            update_path: "/updateImageGenerationConfiguration",
            read_path: "/describeImageGenerationConfiguration",
            member: "ImageGenerationConfiguration",
            configuration: serde_json::json!({
                "Status": "ENABLED",
                "ImageSelectorType": "SERVER_TIMESTAMP",
                "DestinationConfig": {
                    "Uri": "s3://kvs-images/stream",
                    "DestinationRegion": "us-east-1"
                },
                // `SamplingInterval` is "the time interval in milliseconds (ms) at which
                // the images need to be generated"; the next row uses its documented
                // minimum of 200 ms.
                "SamplingInterval": 3000,
                "Format": "JPEG",
                "FormatConfig": { "JPEGQuality": "80" },
                "WidthPixels": 1920,
                "HeightPixels": 1080
            }),
        },
        Case {
            case: "a disabled image generation configuration with only required members",
            update_path: "/updateImageGenerationConfiguration",
            read_path: "/describeImageGenerationConfiguration",
            member: "ImageGenerationConfiguration",
            configuration: serde_json::json!({
                "Status": "DISABLED",
                "ImageSelectorType": "PRODUCER_TIMESTAMP",
                "DestinationConfig": {
                    "Uri": "s3://kvs-images-west/stream",
                    "DestinationRegion": "us-west-2"
                },
                "SamplingInterval": 200,
                "Format": "PNG"
            }),
        },
    ];

    for case in &cases {
        let mut request = serde_json::json!({ "StreamName": name });
        request[case.member] = case.configuration.clone();
        let answer = call(&router, case.update_path, request).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected the update to answer 200, got {} {:?}",
            case.case, answer.status, answer.body
        );

        let answer = call(
            &router,
            case.read_path,
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected the read to answer 200, got {} {:?}",
            case.case, answer.status, answer.body
        );
        assert_eq!(
            answer.member(case.member),
            Some(&case.configuration),
            "case {:?}: expected {} to read back as written, got {:?}",
            case.case,
            case.member,
            answer.body
        );

        // Writing no structure deletes the configuration from the stream, so the read
        // reports it absent again.
        let answer = call(
            &router,
            case.update_path,
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected the clearing update to answer 200, got {} {:?}",
            case.case, answer.status, answer.body
        );
        let answer = call(
            &router,
            case.read_path,
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected the read after clearing to answer 200, got {} {:?}",
            case.case, answer.status, answer.body
        );
        assert!(
            answer.reports_null(case.member),
            "case {:?}: expected {} to reach the wire as null after clearing, got {:?}",
            case.case,
            case.member,
            answer.body
        );
    }
}

/// RULE: the resources `DescribeMappedResourceConfiguration` reports for a stream are
/// exactly the signaling channels whose enabled media-storage configuration points at
/// it, each carrying the resource type its own ARN names; a stream already holding
/// another channel's media, or persisting nothing, cannot take a new mapping.
#[tokio::test]
async fn a_mapped_resource_is_reported_from_the_mapping_that_created_it() {
    let router = harness();

    let stream_arn = create_stream(
        &router,
        "ingest-stream",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    let transient_arn = create_stream(
        &router,
        "no-retention-stream",
        serde_json::json!({ "DataRetentionInHours": 0 }),
    )
    .await;
    let channel_arn = create_channel(&router, "ingest-channel").await;
    let other_channel_arn = create_channel(&router, "other-channel").await;
    wait_for_activation();

    let enable = |channel: &str, stream: &str| {
        serde_json::json!({
            "ChannelARN": channel,
            "MediaStorageConfiguration": { "Status": "ENABLED", "StreamARN": stream }
        })
    };

    let answer = call(
        &router,
        "/updateMediaStorageConfiguration",
        enable(&channel_arn, &stream_arn),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"map a channel to a retaining stream\": expected 200, got {} {:?}",
        answer.status, answer.body
    );

    // Both sides of the one mapping report it: the stream side names the channel, the
    // channel side names the stream.
    for request in [
        serde_json::json!({ "StreamName": "ingest-stream" }),
        serde_json::json!({ "StreamARN": stream_arn }),
        serde_json::json!({ "StreamName": "ingest-stream", "MaxResults": 1 }),
    ] {
        let answer = call(&router, "/describeMappedResourceConfiguration", request.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {request:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body.get("MappedResourceConfigurationList"),
            Some(&serde_json::json!([{ "Type": "CHANNEL", "ARN": channel_arn }])),
            "case {request:?}: expected the mapped channel, got {:?}",
            answer.body
        );
        assert!(
            answer.reports_null("NextToken"),
            "case {request:?}: expected NextToken as null on the only page, got {:?}",
            answer.body
        );
    }

    let answer = call(
        &router,
        "/describeMediaStorageConfiguration",
        serde_json::json!({ "ChannelARN": channel_arn }),
    )
    .await;
    assert_eq!(
        answer.body.get("MediaStorageConfiguration"),
        Some(&serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn })),
        "case \"the channel side of the mapping\": got {:?}",
        answer.body
    );

    // A stream holds at most one channel's media — the list is modeled `@length(0..1)`
    // — so a second channel claiming it is refused.
    let answer = call(
        &router,
        "/updateMediaStorageConfiguration",
        enable(&other_channel_arn, &stream_arn),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case \"a second channel claiming a mapped stream\": expected 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "ResourceInUseException",
        "case \"a second channel claiming a mapped stream\": got {:?}",
        answer.body
    );

    // "In order for WebRTC Ingestion to work, the stream must have data retention
    // enabled."
    let answer = call(
        &router,
        "/updateMediaStorageConfiguration",
        enable(&other_channel_arn, &transient_arn),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case \"a stream that persists nothing\": expected 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "NoDataRetentionException",
        "case \"a stream that persists nothing\": got {:?}",
        answer.body
    );

    // A token this listing never issued is not a resume point.
    let answer = call(
        &router,
        "/describeMappedResourceConfiguration",
        serde_json::json!({ "StreamName": "ingest-stream", "NextToken": "bm90LWEtdG9rZW4=" }),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case \"a NextToken this listing never issued\": expected 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "InvalidArgumentException",
        "case \"a NextToken this listing never issued\": got {:?}",
        answer.body
    );

    // Disabling the configuration drops the mapping: "If StorageStatus is disabled, no
    // data will be stored, and the StreamARN parameter will not be needed."
    let answer = call(
        &router,
        "/updateMediaStorageConfiguration",
        serde_json::json!({
            "ChannelARN": channel_arn,
            "MediaStorageConfiguration": { "Status": "DISABLED" }
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"disable the mapping\": expected 200, got {} {:?}",
        answer.status, answer.body
    );
    let answer = call(
        &router,
        "/describeMappedResourceConfiguration",
        serde_json::json!({ "StreamName": "ingest-stream" }),
    )
    .await;
    assert_eq!(
        answer.body.get("MappedResourceConfigurationList"),
        Some(&serde_json::json!([])),
        "case \"after disabling the mapping\": expected an empty list, got {:?}",
        answer.body
    );
}

/// RULE: the media-storage mapping is one-to-one in BOTH directions, so a mapping is
/// only ever established between two unmapped resources: `UpdateMediaStorageConfiguration`
/// refuses with HTTP 400 `ResourceInUseException` when either input of the pair it is
/// asked to map is already mapped to a different resource — the channel's enabled
/// configuration already stores its media in another stream, or the stream already holds
/// another channel's media — leaving the existing mapping exactly as it was; re-stating a
/// channel's own current mapping names the same pair and is served, and disabling the
/// configuration is what frees both sides for a new mapping.
///
/// The rows differ along which input of the pair is already mapped, which resource the
/// call would re-point it to, how many mappings the store holds at the time, and whether
/// the pair named is the one already recorded, with the mapping each stream and each
/// channel reports asserted after EVERY row — a refusal that dropped a mapping would show
/// there even though the call itself answered 400.
#[tokio::test]
async fn re_pointing_an_already_mapped_resource_is_refused_and_keeps_the_mapping() {
    /// One call on the mapping surface, and the whole mapping state it leaves behind.
    struct Row {
        case: &'static str,
        /// Index into the channels, the `ChannelARN` the call addresses.
        channel: usize,
        /// Index into the streams for an ENABLED configuration; `None` sends the
        /// DISABLED form, which needs no `StreamARN`.
        stream: Option<usize>,
        status: u16,
        /// The wire error code, or `""` when the row is served.
        code: &'static str,
        /// Per stream, the channel whose media it holds once this row has been answered.
        mapped_after: [Option<usize>; 3],
    }

    let router = harness();

    // Three retaining streams and two channels: every row below maps one of the channels
    // onto one of the streams, so a refusal has somewhere else it could wrongly have
    // written to.
    let stream_names = ["map-stream-a", "map-stream-b", "map-stream-c"];
    let mut stream_arns = Vec::new();
    for name in stream_names {
        stream_arns.push(
            create_stream(
                &router,
                name,
                serde_json::json!({ "DataRetentionInHours": 24 }),
            )
            .await,
        );
    }
    let channel_names = ["map-channel-one", "map-channel-two"];
    let mut channel_arns = Vec::new();
    for name in channel_names {
        channel_arns.push(create_channel(&router, name).await);
    }
    for name in stream_names {
        poll_until_active(&router, name).await;
    }
    for name in channel_names {
        poll_until_channel_active(&router, name).await;
    }

    let rows = [
        Row {
            case: "map an unmapped channel onto an unmapped stream",
            channel: 0,
            stream: Some(0),
            status: 200,
            code: "",
            mapped_after: [Some(0), None, None],
        },
        Row {
            case: "re-point a mapped channel onto a second stream",
            channel: 0,
            stream: Some(1),
            status: 400,
            code: "ResourceInUseException",
            mapped_after: [Some(0), None, None],
        },
        Row {
            case: "re-point a mapped channel onto a third stream",
            channel: 0,
            stream: Some(2),
            status: 400,
            code: "ResourceInUseException",
            mapped_after: [Some(0), None, None],
        },
        Row {
            case: "re-state a mapped channel's own current mapping",
            channel: 0,
            stream: Some(0),
            status: 200,
            code: "",
            mapped_after: [Some(0), None, None],
        },
        Row {
            case: "claim a mapped stream for a second channel",
            channel: 1,
            stream: Some(0),
            status: 400,
            code: "ResourceInUseException",
            mapped_after: [Some(0), None, None],
        },
        Row {
            case: "map a second unmapped channel onto an unmapped stream",
            channel: 1,
            stream: Some(1),
            status: 200,
            code: "",
            mapped_after: [Some(0), Some(1), None],
        },
        Row {
            case: "re-point the second mapped channel while two mappings are held",
            channel: 1,
            stream: Some(2),
            status: 400,
            code: "ResourceInUseException",
            mapped_after: [Some(0), Some(1), None],
        },
        Row {
            case: "disable a mapped channel's configuration",
            channel: 0,
            stream: None,
            status: 200,
            code: "",
            mapped_after: [None, Some(1), None],
        },
        Row {
            case: "map the freed channel onto a stream nothing holds",
            channel: 0,
            stream: Some(2),
            status: 200,
            code: "",
            mapped_after: [None, Some(1), Some(0)],
        },
    ];

    for row in &rows {
        let configuration = match row.stream {
            Some(index) => serde_json::json!({
                "Status": "ENABLED",
                "StreamARN": stream_arns[index]
            }),
            None => serde_json::json!({ "Status": "DISABLED" }),
        };
        let answer = call(
            &router,
            "/updateMediaStorageConfiguration",
            serde_json::json!({
                "ChannelARN": channel_arns[row.channel],
                "MediaStorageConfiguration": configuration
            }),
        )
        .await;
        assert_eq!(
            answer.status, row.status,
            "case {:?}: expected HTTP {}, got {} {:?}",
            row.case, row.status, answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            row.code,
            "case {:?}: expected error code {:?}, got {:?}",
            row.case,
            row.code,
            answer.body
        );
        if !row.code.is_empty() {
            assert_eq!(
                answer.message(),
                kvs::state::MEDIA_STORAGE_IN_USE_MESSAGE,
                "case {:?}: expected the media-storage conflict sentence, got {:?}",
                row.case,
                answer.body
            );
        }

        // The stream side of every mapping, read back through the listing that reports
        // it: a refusal that had overwritten the channel's record would show up here as a
        // mapping that moved.
        for (index, stream_name) in stream_names.iter().enumerate() {
            let listing = call(
                &router,
                "/describeMappedResourceConfiguration",
                serde_json::json!({ "StreamName": stream_name }),
            )
            .await;
            let expected = match row.mapped_after[index] {
                Some(channel) => {
                    serde_json::json!([{ "Type": "CHANNEL", "ARN": channel_arns[channel] }])
                }
                None => serde_json::json!([]),
            };
            assert_eq!(
                listing.body.get("MappedResourceConfigurationList"),
                Some(&expected),
                "case {:?}: expected stream {stream_name:?} to report {expected:?}, got {:?}",
                row.case,
                listing.body
            );
        }

        // ... and the channel side of the same mapping, which is the read the error's own
        // remedy list names first.
        for (index, channel_name) in channel_names.iter().enumerate() {
            let expected_stream = row
                .mapped_after
                .iter()
                .position(|holder| *holder == Some(index));
            let read = call(
                &router,
                "/describeMediaStorageConfiguration",
                serde_json::json!({ "ChannelName": channel_name }),
            )
            .await;
            let configuration = read.body.get("MediaStorageConfiguration");
            let reported = (
                configuration
                    .and_then(|value| value.get("Status"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
                configuration
                    .and_then(|value| value.get("StreamARN"))
                    .and_then(serde_json::Value::as_str),
            );
            let expected = match expected_stream {
                Some(stream) => ("ENABLED", Some(stream_arns[stream].as_str())),
                None => ("DISABLED", None),
            };
            assert_eq!(
                reported, expected,
                "case {:?}: expected channel {channel_name:?} to report {expected:?}, got {:?}",
                row.case, read.body
            );
        }
    }
}

/// RULE: a stream's edge configuration is the one the latest
/// `StartEdgeConfigurationUpdate` submitted; it is reported `SYNCING` until the clock
/// owes it the terminal status, a second update during that window is refused, and
/// `CreationTime` stays at the first submission while `LastUpdatedTime` moves.
///
/// The two rows differ along which optional members of `EdgeConfig` they carry.
#[tokio::test]
async fn an_edge_configuration_round_trips_and_reaches_its_terminal_sync_status() {
    let router = harness();
    create_stream(
        &router,
        "edge-stream",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    wait_for_activation();

    // Every value here satisfies the modeled constraint of its member, so the boundary
    // validator is the oracle: `HubDeviceArn`'s IoT-thing pattern,
    // `MediaUriSecretArn`'s Secrets Manager pattern, `MediaUriType`'s enum,
    // `ScheduleExpression`'s 11..100 length, `DurationInSeconds`' 60..3600 range,
    // `EdgeRetentionInHours`' 1..720 and `MaxLocalMediaSizeInMB`' 64..2000000.
    let full = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/edge-hub",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera-credentials",
                "MediaUriType": "RTSP_URI"
            },
            "ScheduleConfig": { "ScheduleExpression": "0 0 12 * * ?", "DurationInSeconds": 120 }
        },
        "UploaderConfig": {
            "ScheduleConfig": { "ScheduleExpression": "0 30 * * * ?", "DurationInSeconds": 3600 }
        },
        "DeletionConfig": {
            "EdgeRetentionInHours": 24,
            "LocalSizeConfig": {
                "MaxLocalMediaSizeInMB": 128,
                "StrategyOnFullSize": "DELETE_OLDEST_MEDIA"
            },
            "DeleteAfterUpload": true
        }
    });
    let minimal = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/edge-hub-2",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:file-credentials",
                "MediaUriType": "FILE_URI"
            }
        }
    });

    let mut first_creation_time: Option<serde_json::Value> = None;

    for (case, config) in [
        ("every optional member carried", &full),
        ("only the required members carried", &minimal),
    ] {
        let answer = call(
            &router,
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": "edge-stream", "EdgeConfig": config }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body.get("SyncStatus").and_then(serde_json::Value::as_str),
            Some("SYNCING"),
            "case {case:?}: a submitted configuration starts SYNCING, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body.get("EdgeConfig"),
            Some(config),
            "case {case:?}: expected the submitted EdgeConfig back, got {:?}",
            answer.body
        );
        let creation_time = answer
            .body
            .get("CreationTime")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a CreationTime: {:?}", answer.body));

        // Read straight back: the caller still observes the transient sync status, and
        // the configuration it submitted.
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": "edge-stream" }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the read to answer 200, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body.get("SyncStatus").and_then(serde_json::Value::as_str),
            Some("SYNCING"),
            "case {case:?}: expected SYNCING inside the sync span, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body.get("EdgeConfig"),
            Some(config),
            "case {case:?}: expected the stored EdgeConfig, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body.get("StreamName").and_then(serde_json::Value::as_str),
            Some("edge-stream"),
            "case {case:?}: expected the StreamName, got {:?}",
            answer.body
        );
        // Nothing has failed and no Edge Agent has reported a job, so these members
        // reach the wire as null rather than as absent keys or invented status.
        for member in ["FailedStatusDetails", "EdgeAgentStatus"] {
            assert!(
                answer.reports_null(member),
                "case {case:?}: expected {member} to reach the wire as null, got {:?}",
                answer.body
            );
        }

        // A second submission inside the sync window is refused.
        let answer = call(
            &router,
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": "edge-stream", "EdgeConfig": config }),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected a second update inside the sync span to be refused, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ResourceInUseException",
            "case {case:?}: got {:?}",
            answer.body
        );

        // The clock, not a reader, is what moves the sync status on.
        std::thread::sleep(kvs::state::EDGE_SYNC_SPAN + Duration::from_millis(150));
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": "edge-stream" }),
        )
        .await;
        assert_eq!(
            answer.body.get("SyncStatus").and_then(serde_json::Value::as_str),
            Some("IN_SYNC"),
            "case {case:?}: expected IN_SYNC past the sync span, got {:?}",
            answer.body
        );

        match &first_creation_time {
            None => first_creation_time = Some(creation_time),
            Some(first) => assert_eq!(
                &creation_time, first,
                "case {case:?}: expected CreationTime to stay at the first submission {first:?}, got {creation_time:?}"
            ),
        }
    }

    // A stream of its own carries its own (absent) edge configuration.
    create_stream(&router, "edge-free-stream", serde_json::json!({})).await;
    let answer = call(
        &router,
        "/describeEdgeConfiguration",
        serde_json::json!({ "StreamName": "edge-free-stream" }),
    )
    .await;
    assert_eq!(
        answer.status, 404,
        "case \"a stream with no edge configuration\": expected 404, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "StreamEdgeConfigurationNotFoundException",
        "case \"a stream with no edge configuration\": got {:?}",
        answer.body
    );
}

/// One configuration write, as the state gate below drives it.
struct Write {
    case: &'static str,
    update_path: &'static str,
    read_path: &'static str,
    member: &'static str,
    /// The configuration the stream is given while it is still `ACTIVE`, so a refusal
    /// is shown to leave a STORED value alone.
    stored: serde_json::Value,
    /// The structure the refused write carries, or `None` for the form that carries no
    /// structure — the one that would DELETE the stored configuration.
    written: Option<serde_json::Value>,
    /// Whether the refused write addresses the stream by `StreamARN` rather than
    /// `StreamName`: the rule is about the stream's status, not about how it is named.
    by_arn: bool,
}

/// The configuration writes the state gate is driven over. Each row's `stored` and
/// `written` structures satisfy their member's modeled shape, so the boundary validator
/// passes them through to the rule under test.
fn gated_writes() -> Vec<Write> {
    vec![
        Write {
            case: "a notification configuration replaced by another",
            update_path: "/updateNotificationConfiguration",
            read_path: "/describeNotificationConfiguration",
            member: "NotificationConfiguration",
            stored: serde_json::json!({
                "Status": "ENABLED",
                "DestinationConfig": {
                    "Uri": "arn:aws:sns:us-east-1:000000000000:kvs-fragment-notifications"
                }
            }),
            written: Some(serde_json::json!({
                "Status": "DISABLED",
                "DestinationConfig": { "Uri": "https://example.test/fragments" }
            })),
            by_arn: false,
        },
        Write {
            case: "a notification configuration deleted by a write carrying no structure",
            update_path: "/updateNotificationConfiguration",
            read_path: "/describeNotificationConfiguration",
            member: "NotificationConfiguration",
            stored: serde_json::json!({
                "Status": "DISABLED",
                "DestinationConfig": { "Uri": "https://example.test/second" }
            }),
            written: None,
            by_arn: true,
        },
        Write {
            case: "an image generation configuration replaced by another",
            update_path: "/updateImageGenerationConfiguration",
            read_path: "/describeImageGenerationConfiguration",
            member: "ImageGenerationConfiguration",
            stored: serde_json::json!({
                "Status": "ENABLED",
                "ImageSelectorType": "SERVER_TIMESTAMP",
                "DestinationConfig": {
                    "Uri": "s3://kvs-images/stream",
                    "DestinationRegion": "us-east-1"
                },
                "SamplingInterval": 3000,
                "Format": "JPEG",
                "FormatConfig": { "JPEGQuality": "80" },
                "WidthPixels": 1920,
                "HeightPixels": 1080
            }),
            written: Some(serde_json::json!({
                "Status": "DISABLED",
                "ImageSelectorType": "PRODUCER_TIMESTAMP",
                "DestinationConfig": {
                    "Uri": "s3://kvs-images-west/stream",
                    "DestinationRegion": "us-west-2"
                },
                "SamplingInterval": 200,
                "Format": "PNG"
            })),
            by_arn: true,
        },
        Write {
            case: "an image generation configuration deleted by a write carrying no structure",
            update_path: "/updateImageGenerationConfiguration",
            read_path: "/describeImageGenerationConfiguration",
            member: "ImageGenerationConfiguration",
            stored: serde_json::json!({
                "Status": "ENABLED",
                "ImageSelectorType": "PRODUCER_TIMESTAMP",
                "DestinationConfig": {
                    "Uri": "s3://kvs-images-second/stream",
                    "DestinationRegion": "eu-west-1"
                },
                "SamplingInterval": 1000,
                "Format": "JPEG"
            }),
            written: None,
            by_arn: false,
        },
    ]
}

/// The request one row sends, addressed as the row says.
fn write_request(write: &Write, name: &str, arn: &str) -> serde_json::Value {
    let mut request = if write.by_arn {
        serde_json::json!({ "StreamARN": arn })
    } else {
        serde_json::json!({ "StreamName": name })
    };
    if let Some(configuration) = &write.written {
        request[write.member] = configuration.clone();
    }
    request
}

/// RULE: a configuration WRITE addressed to a stream the store holds in any status
/// other than `ACTIVE` is the modeled `ResourceInUseException` (HTTP 400) carrying this
/// service's one non-active sentence, and the configuration the stream carries does not
/// move — the status is exactly what the model documents that error for ("if the
/// provided input StreamARN or ChannelARN is not in Active status … The DescribeStream
/// … API to determine the status of the resource").
///
/// The rows differ along which configuration is written (notification,
/// image-generation), the FORM of the write (a structure that would replace the stored
/// one, and the request carrying no structure, which would delete it) and how the
/// stream is addressed (`StreamName`, `StreamARN`). Every row is driven in the one
/// non-terminal status a created stream reports before the clock owes it `ACTIVE`.
#[tokio::test]
async fn a_configuration_write_to_a_creating_stream_is_refused_as_in_use() {
    let router = harness();

    for (index, write) in gated_writes().into_iter().enumerate() {
        let name = format!("creating-{index}-{}", write.member);
        // The stream is addressed in the window its creation leaves it in: "an
        // asynchronous operation", so the record reports `CREATING` until the clock
        // owes it `ACTIVE`.
        let arn = create_stream(
            &router,
            &name,
            serde_json::json!({ "DataRetentionInHours": 24 }),
        )
        .await;

        let answer = call(
            &router,
            write.update_path,
            write_request(&write, &name, &arn),
        )
        .await;
        assert_refused_as_in_use(&answer, write.case, "CREATING");

        // Nothing was written: once the stream settles, the configuration the refused
        // write carried is not there.
        poll_until_active(&router, &name).await;
        let answer = call(
            &router,
            write.read_path,
            serde_json::json!({ "StreamName": &name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: the read of the settled stream: got {} {:?}",
            write.case, answer.status, answer.body
        );
        assert_eq!(
            answer.member(write.member),
            None,
            "case {:?}: a refused write must store no {}, got {:?}",
            write.case,
            write.member,
            answer.body
        );
        assert!(
            answer.reports_null(write.member),
            "case {:?}: expected {} to reach the wire as null, got {:?}",
            write.case,
            write.member,
            answer.body
        );
    }
}

/// RULE: the same refusal for the other non-terminal status a stream record carries —
/// `DELETING`, the status `DeleteStream` leaves it in while its removal is owed. The
/// configuration the stream already carries is reported unchanged afterwards, so the
/// refused write (including the form that would have deleted it) stored nothing.
///
/// The rows are [`gated_writes`]: the same four writes, each now landing on a stream
/// that HAS a configuration.
#[tokio::test]
async fn a_configuration_write_to_a_deleting_stream_is_refused_as_in_use() {
    let router = harness();

    for (index, write) in gated_writes().into_iter().enumerate() {
        let name = format!("deleting-{index}-{}", write.member);
        let arn = create_stream(
            &router,
            &name,
            serde_json::json!({ "DataRetentionInHours": 24 }),
        )
        .await;
        poll_until_active(&router, &name).await;

        // The configuration the stream really carries, written while it is `ACTIVE`.
        let mut seed = serde_json::json!({ "StreamName": &name });
        seed[write.member] = write.stored.clone();
        let answer = call(&router, write.update_path, seed).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: the seeding write of an ACTIVE stream: got {} {:?}",
            write.case, answer.status, answer.body
        );

        // "This method marks the stream for deletion": the record stays readable,
        // reporting `DELETING`, while the clock owes its removal.
        let answer = call(
            &router,
            "/deleteStream",
            serde_json::json!({ "StreamARN": &arn }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: DeleteStream of the ACTIVE stream: got {} {:?}",
            write.case, answer.status, answer.body
        );

        let answer = call(
            &router,
            write.update_path,
            write_request(&write, &name, &arn),
        )
        .await;
        assert_refused_as_in_use(&answer, write.case, "DELETING");

        // The refused write left the stored configuration exactly as it was.
        let answer = call(
            &router,
            write.read_path,
            serde_json::json!({ "StreamName": &name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: the read of the marked stream: got {} {:?}",
            write.case, answer.status, answer.body
        );
        assert_eq!(
            answer.member(write.member),
            Some(&write.stored),
            "case {:?}: expected {} to stay {:?}, got {:?}",
            write.case,
            write.member,
            write.stored,
            answer.body
        );
    }
}

/// RULE: the same state gate on the edge-configuration submission, which is a WRITE to
/// the same stream record: a submission addressed to a stream that is not `ACTIVE` is
/// the modeled `ResourceInUseException` (HTTP 400) with the non-active sentence, and the
/// configuration the stream carries does not move. The gate is read BEFORE the
/// sync-status condition this operation also refuses on, so a stream whose removal is
/// under way is answered about its own status.
///
/// The two cases are the two non-terminal statuses a stream record carries, and the
/// submissions differ along which optional members of `EdgeConfig` they carry.
#[tokio::test]
async fn an_edge_configuration_submitted_to_a_stream_that_is_not_active_is_refused_as_in_use() {
    let router = harness();

    // Both configurations satisfy the modeled constraints of their members, so the
    // boundary validator passes them through to the rule under test.
    let minimal = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/gate-hub",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera-credentials",
                "MediaUriType": "RTSP_URI"
            }
        }
    });
    let full = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/gate-hub-2",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera-credentials",
                "MediaUriType": "FILE_URI"
            },
            "ScheduleConfig": { "ScheduleExpression": "0 0 12 * * ?", "DurationInSeconds": 120 }
        },
        "DeletionConfig": { "EdgeRetentionInHours": 24, "LocalSizeConfig": { "MaxLocalMediaSizeInMB": 128 } }
    });

    // The CREATING window: the record is addressable the moment `CreateStream` answers,
    // and reports `CREATING` until the clock owes it `ACTIVE`.
    create_stream(
        &router,
        "edge-gate-creating",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    let answer = call(
        &router,
        "/startEdgeConfigurationUpdate",
        serde_json::json!({ "StreamName": "edge-gate-creating", "EdgeConfig": &minimal }),
    )
    .await;
    assert_refused_as_in_use(
        &answer,
        "an edge configuration submitted for a stream still being created",
        "CREATING",
    );
    // Nothing was stored: the settled stream still has no edge configuration at all,
    // which is what makes its read the modeled 404.
    poll_until_active(&router, "edge-gate-creating").await;
    let answer = call(
        &router,
        "/describeEdgeConfiguration",
        serde_json::json!({ "StreamName": "edge-gate-creating" }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (404, "StreamEdgeConfigurationNotFoundException"),
        "case \"a refused submission stores no edge configuration\": got {} {:?}",
        answer.status,
        answer.body
    );

    // The DELETING window: the record stays readable, carrying the configuration an
    // accepted submission stored, while the clock owes its removal.
    let arn = create_stream(
        &router,
        "edge-gate-deleting",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    poll_until_active(&router, "edge-gate-deleting").await;
    let answer = call(
        &router,
        "/startEdgeConfigurationUpdate",
        serde_json::json!({ "StreamName": "edge-gate-deleting", "EdgeConfig": &minimal }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the seeding submission of an ACTIVE stream\": got {} {:?}",
        answer.status, answer.body
    );
    let answer = call(
        &router,
        "/deleteStream",
        serde_json::json!({ "StreamARN": &arn }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"DeleteStream of the ACTIVE stream\": got {} {:?}",
        answer.status, answer.body
    );
    let answer = call(
        &router,
        "/startEdgeConfigurationUpdate",
        serde_json::json!({ "StreamARN": &arn, "EdgeConfig": &full }),
    )
    .await;
    assert_refused_as_in_use(
        &answer,
        "an edge configuration submitted for a stream marked for deletion",
        "DELETING",
    );
    let answer = call(
        &router,
        "/describeEdgeConfiguration",
        serde_json::json!({ "StreamName": "edge-gate-deleting" }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the read of the marked stream\": got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.member("EdgeConfig"),
        Some(&minimal),
        "case \"a refused submission leaves the stored EdgeConfig\": expected {minimal:?}, \
         got {:?}",
        answer.body
    );
}

/// `Version`'s modeled `@length` bounds, from
/// `smithy_query(query="shape", shape="Version")`.
const VERSION_MIN_LENGTH: usize = 1;
/// See [`VERSION_MIN_LENGTH`].
const VERSION_MAX_LENGTH: usize = 64;

/// Assert one token satisfies the modeled `Version` shape (`@length` 1..64, `@pattern`
/// `^[a-zA-Z0-9]+$`), so a re-minted token is one a caller can hand back as
/// `CurrentVersion` without the boundary validator refusing it.
fn assert_modeled_version(case: &str, token: &str) {
    assert!(
        token.chars().all(|symbol| symbol.is_ascii_alphanumeric()),
        "case {case:?}: a Version must satisfy ^[a-zA-Z0-9]+$, got {token:?}"
    );
    let length = token.chars().count();
    assert!(
        (VERSION_MIN_LENGTH..=VERSION_MAX_LENGTH).contains(&length),
        "case {case:?}: expected a Version length within \
         {VERSION_MIN_LENGTH}..={VERSION_MAX_LENGTH}, got {length} in {token:?}"
    );
}

/// The `Version` `DescribeSignalingChannel` reports for the channel `name`.
async fn channel_version(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answer = call(
        router,
        "/describeSignalingChannel",
        serde_json::json!({ "ChannelName": name }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: DescribeSignalingChannel {name:?} expected 200, got {} {:?}",
        answer.status, answer.body
    );
    answer
        .body
        .pointer("/ChannelInfo/Version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no ChannelInfo.Version in {:?}", answer.body))
        .to_string()
}

/// Look at `DescribeSignalingChannel` until `name` reports [`ACTIVE`], the status a
/// media-storage write needs the channel it addresses to be in.
///
/// The companion of [`poll_until_active`] for the channel surface, and for the same
/// reason: the CONDITION is what a case waits on rather than a stretch of the clock, and
/// the deadline is a hung-store bound rather than a timing assertion.
async fn poll_until_channel_active(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVATION_DEADLINE;
    loop {
        let answer = call(
            router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        let status = answer
            .body
            .get("ChannelInfo")
            .and_then(|info| info.get("ChannelStatus"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status == ACTIVE {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "channel {name:?} never reached {ACTIVE}: last status {status:?} in {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert a mutation guarded by a stale `CurrentVersion` is refused: HTTP 400,
/// `VersionMismatchException`, and the fixed version-conflict sentence of the resource
/// whose version was compared.
fn assert_stale_version_refused(answer: &Answer, case: &str, expected_message: &str) {
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "VersionMismatchException"),
        "case {case:?}: a CurrentVersion read before the configuration write must be stale, \
         got {} {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.message(),
        expected_message,
        "case {case:?}: expected Message {expected_message:?}, got {:?}",
        answer.body
    );
}

/// One configuration write of a stream record, as a row of the table below.
struct StreamWrite {
    case: &'static str,
    /// The request path the write is sent to.
    path: &'static str,
    /// The request the write carries, apart from the identifier the row addresses the
    /// stream by, which is merged in per row.
    body: serde_json::Value,
    /// Whether the row names the stream by `StreamARN` rather than by `StreamName`, so
    /// the rule is exercised over both halves of the identifier pair every one of these
    /// writes accepts.
    by_arn: bool,
    /// A write sent FIRST, so the row under test rewrites or clears a configuration the
    /// stream already carries rather than storing its first one.
    seed: Option<serde_json::Value>,
}

/// RULE: an operation that WRITES a stored record re-mints that record's `Version`, the
/// opaque optimistic-concurrency token every `CurrentVersion`-guarded mutation is
/// compared against ("When you update a stream, Kinesis Video Streams assigns a new
/// version number"), so the token a caller read before the write no longer satisfies
/// that guard.
///
/// The rows are the configuration writes of a stream record — the notification
/// configuration, the image-generation configuration and the edge configuration — each
/// in the forms the rule generalises over: storing a configuration, rewriting one,
/// clearing one, and addressing the stream by either half of its identifier pair.
#[tokio::test]
async fn a_configuration_write_remints_the_stream_record_s_version() {
    let router = harness();

    // Every value satisfies the modeled constraint of its member, so the boundary
    // validator passes each request through to the rule under test.
    let notification = serde_json::json!({
        "Status": "ENABLED",
        "DestinationConfig": { "Uri": "arn:aws:sns:us-east-1:000000000000:stream-notifications" }
    });
    let image_generation = serde_json::json!({
        "Status": "ENABLED",
        "ImageSelectorType": "SERVER_TIMESTAMP",
        "DestinationConfig": { "Uri": "s3://image-destination/prefix", "DestinationRegion": "us-east-1" },
        "SamplingInterval": 3000,
        "Format": "JPEG"
    });
    let edge_config = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/version-hub",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera-credentials",
                "MediaUriType": "RTSP_URI"
            }
        }
    });

    let rows: &[StreamWrite] = &[
        StreamWrite {
            case: "a notification configuration stored on a stream that had none",
            path: "/updateNotificationConfiguration",
            body: serde_json::json!({ "NotificationConfiguration": notification.clone() }),
            by_arn: false,
            seed: None,
        },
        StreamWrite {
            case: "a notification configuration cleared from a stream that carried one",
            path: "/updateNotificationConfiguration",
            body: serde_json::json!({}),
            by_arn: true,
            seed: Some(serde_json::json!({ "NotificationConfiguration": notification.clone() })),
        },
        StreamWrite {
            case: "an image-generation configuration stored on a stream that had none",
            path: "/updateImageGenerationConfiguration",
            body: serde_json::json!({
                "ImageGenerationConfiguration": image_generation.clone()
            }),
            by_arn: true,
            seed: None,
        },
        StreamWrite {
            case: "an image-generation configuration cleared from a stream that carried one",
            path: "/updateImageGenerationConfiguration",
            body: serde_json::json!({}),
            by_arn: false,
            seed: Some(serde_json::json!({
                "ImageGenerationConfiguration": image_generation.clone()
            })),
        },
        StreamWrite {
            case: "an edge configuration submitted for a stream",
            path: "/startEdgeConfigurationUpdate",
            body: serde_json::json!({ "EdgeConfig": edge_config.clone() }),
            by_arn: false,
            seed: None,
        },
    ];

    // Every stream is created first and then polled, so the rows wait on ONE activation
    // window between them rather than one each.
    let mut arns: Vec<String> = Vec::new();
    for index in 0..rows.len() {
        arns.push(
            create_stream(
                &router,
                &format!("version-write-{index}"),
                serde_json::json!({ "DataRetentionInHours": 24 }),
            )
            .await,
        );
    }
    for index in 0..rows.len() {
        poll_until_active(&router, &format!("version-write-{index}")).await;
    }

    let mut minted: Vec<(String, String)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let name = format!("version-write-{index}");
        let arn = arns[index].clone();
        // The identifier the row addresses the stream by, merged into its request.
        let request = |extra: &serde_json::Value| {
            let mut request = extra.clone();
            if let Some(members) = request.as_object_mut() {
                if row.by_arn {
                    members.insert("StreamARN".to_string(), serde_json::json!(arn.clone()));
                } else {
                    members.insert("StreamName".to_string(), serde_json::json!(name.clone()));
                }
            }
            request
        };

        if let Some(seed) = row.seed.as_ref() {
            let answer = call(&router, row.path, request(seed)).await;
            assert_eq!(
                answer.status, 200,
                "case {:?}: the seeding write expected 200, got {} {:?}",
                row.case, answer.status, answer.body
            );
        }

        let before = stream_version(&router, &name).await;
        let answer = call(&router, row.path, request(&row.body)).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: the configuration write expected 200, got {} {:?}",
            row.case, answer.status, answer.body
        );

        let after = stream_version(&router, &name).await;
        assert_modeled_version(row.case, &after);
        assert_ne!(
            after, before,
            "case {:?}: the write must re-mint the record's Version, still {after:?}",
            row.case
        );
        minted.push((row.case.to_string(), after.clone()));

        // What the token is FOR: the guard the next mutation applies. The version read
        // before the write is stale, and the re-minted one is what the record now takes.
        let answer = call(
            &router,
            "/updateDataRetention",
            serde_json::json!({
                "StreamName": &name,
                "CurrentVersion": &before,
                "Operation": "INCREASE_DATA_RETENTION",
                "DataRetentionChangeInHours": 1
            }),
        )
        .await;
        assert_stale_version_refused(&answer, row.case, STREAM_VERSION_MISMATCH);

        let answer = call(
            &router,
            "/updateDataRetention",
            serde_json::json!({
                "StreamName": &name,
                "CurrentVersion": &after,
                "Operation": "INCREASE_DATA_RETENTION",
                "DataRetentionChangeInHours": 1
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: the re-minted Version must be the one the record takes, got {} {:?}",
            row.case, answer.status, answer.body
        );
    }

    // One record's token is its own: no two of the writes above landed the same one.
    for (left_index, (left_case, left)) in minted.iter().enumerate() {
        for (right_case, right) in minted.iter().skip(left_index + 1) {
            assert_ne!(
                left, right,
                "case {left_case:?} vs {right_case:?}: two re-minted tokens must differ, \
                 both {left:?}"
            );
        }
    }
}

/// RULE (the same one, on the channel record): `UpdateMediaStorageConfiguration` writes
/// the signaling-channel record, so it re-mints that record's `Version` — the token
/// `CurrentVersion` on the channel mutations is compared against.
///
/// The two writes are the two forms the configuration takes: enabling it against a
/// retaining stream, and disabling it again.
#[tokio::test]
async fn a_media_storage_write_remints_the_channel_record_s_version() {
    let router = harness();

    /// What this service says when a channel mutation's `CurrentVersion` is not the
    /// stored one, from [`kvs::state::CHANNEL_VERSION_MISMATCH_MESSAGE`].
    const CHANNEL_MISMATCH: &str =
        "The provided channel version does not match the existing channel version.";

    let stream_arn = create_stream(
        &router,
        "version-media-stream",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    let channel_arn = create_channel(&router, "version-media-channel").await;
    poll_until_active(&router, "version-media-stream").await;
    poll_until_channel_active(&router, "version-media-channel").await;

    // (case, the configuration the write stores)
    let rows: &[(&str, serde_json::Value)] = &[
        (
            "the media-storage configuration enabled against a retaining stream",
            serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn.clone() }),
        ),
        (
            "the media-storage configuration disabled again",
            serde_json::json!({ "Status": "DISABLED" }),
        ),
    ];

    let mut first_read: Option<String> = None;
    let mut current = channel_version(&router, "at creation", "version-media-channel").await;
    for (case, configuration) in rows {
        first_read.get_or_insert(current.clone());
        let answer = call(
            &router,
            "/updateMediaStorageConfiguration",
            serde_json::json!({
                "ChannelARN": channel_arn.clone(),
                "MediaStorageConfiguration": configuration.clone()
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the configuration write expected 200, got {} {:?}",
            answer.status, answer.body
        );

        let after = channel_version(&router, case, "version-media-channel").await;
        assert_modeled_version(case, &after);
        assert_ne!(
            after, current,
            "case {case:?}: the write must re-mint the record's Version, still {after:?}"
        );
        current = after;
    }

    // What the token is FOR: the channel's own guarded mutation refuses the version read
    // before the configuration writes, and takes the one they left.
    let stale = first_read.expect("the table has at least one row");
    let answer = call(
        &router,
        "/updateSignalingChannel",
        serde_json::json!({
            "ChannelARN": channel_arn.clone(),
            "CurrentVersion": stale,
            "SingleMasterConfiguration": { "MessageTtlSeconds": 60 }
        }),
    )
    .await;
    assert_stale_version_refused(
        &answer,
        "a channel version read before the media-storage writes",
        CHANNEL_MISMATCH,
    );

    let answer = call(
        &router,
        "/updateSignalingChannel",
        serde_json::json!({
            "ChannelARN": channel_arn.clone(),
            "CurrentVersion": current.clone(),
            "SingleMasterConfiguration": { "MessageTtlSeconds": 60 }
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the re-minted channel version\": expected 200, got {} {:?}",
        answer.status, answer.body
    );
}

/// The `Version` `DescribeStream` reports for `name`, which the retention update has to
/// quote as its `CurrentVersion`.
async fn stream_version(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call(
        router,
        "/describeStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    answer
        .body
        .get("StreamInfo")
        .and_then(|info| info.get("Version"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("stream {name:?}: StreamInfo carries a Version: {:?}", answer.body))
        .to_string()
}

/// Look at `DescribeEdgeConfiguration` until the stream's edge configuration reports the
/// terminal sync status, which a FURTHER submission for the same stream needs: "You will
/// have to wait for the sync status to reach a terminal state such as: IN_SYNC, or
/// SYNC_FAILED, before using this API again."
///
/// Condition-driven under the same generous deadline as [`poll_until_active`].
async fn poll_until_edge_synced(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVATION_DEADLINE;
    loop {
        let answer = call(
            router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        let status = answer
            .body
            .get("SyncStatus")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status != kvs::state::SYNC_STATUS_SYNCING {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the edge configuration of {name:?} never left {status:?} in {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One configuration write whose model declares `NoDataRetentionException`.
struct RetentionGated {
    case: &'static str,
    path: &'static str,
    /// The request, built from the stream's name and ARN and from the ARN of a channel
    /// created for this row, since the media-storage write addresses the CHANNEL and
    /// names the stream inside its configuration.
    request: fn(&str, &str, &str) -> serde_json::Value,
}

/// Every operation of this service whose model declares `NoDataRetentionException`,
/// each as a request that reaches its handler, from
/// `smithy_query(query="operation", operation="StartEdgeConfigurationUpdate,
/// UpdateNotificationConfiguration,UpdateImageGenerationConfiguration,
/// UpdateMediaStorageConfiguration")`. Every value satisfies its member's modeled
/// constraint, so the boundary validator passes the request through to the rule under
/// test.
///
/// The rows differ along which configuration is written, which identifier of the stream
/// the request carries, and whether the request stores a configuration or clears one.
fn retention_gated_writes() -> Vec<RetentionGated> {
    vec![
        RetentionGated {
            case: "an edge configuration addressed by StreamName",
            path: "/startEdgeConfigurationUpdate",
            request: |name, _arn, _channel| {
                serde_json::json!({
                    "StreamName": name,
                    "EdgeConfig": {
                        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/retention-hub",
                        "RecorderConfig": {
                            "MediaSourceConfig": {
                                "MediaUriSecretArn":
                                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:rtsp",
                                "MediaUriType": "RTSP_URI"
                            }
                        }
                    }
                })
            },
        },
        RetentionGated {
            case: "an edge configuration addressed by StreamARN",
            path: "/startEdgeConfigurationUpdate",
            request: |_name, arn, _channel| {
                serde_json::json!({
                    "StreamARN": arn,
                    "EdgeConfig": {
                        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/retention-hub-2",
                        "RecorderConfig": {
                            "MediaSourceConfig": {
                                "MediaUriSecretArn":
                                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:file",
                                "MediaUriType": "FILE_URI"
                            },
                            "ScheduleConfig": {
                                "ScheduleExpression": "0 0 12 * * ?",
                                "DurationInSeconds": 120
                            }
                        }
                    }
                })
            },
        },
        RetentionGated {
            case: "a notification configuration stored",
            path: "/updateNotificationConfiguration",
            request: |name, _arn, _channel| {
                serde_json::json!({
                    "StreamName": name,
                    "NotificationConfiguration": {
                        "Status": "ENABLED",
                        "DestinationConfig": {
                            "Uri": "arn:aws:sns:us-east-1:000000000000:kvs-retention-gate"
                        }
                    }
                })
            },
        },
        RetentionGated {
            case: "a notification configuration cleared by a write carrying no structure",
            path: "/updateNotificationConfiguration",
            request: |_name, arn, _channel| serde_json::json!({ "StreamARN": arn }),
        },
        RetentionGated {
            case: "an image generation configuration stored",
            path: "/updateImageGenerationConfiguration",
            request: |name, _arn, _channel| {
                serde_json::json!({
                    "StreamName": name,
                    "ImageGenerationConfiguration": {
                        "Status": "ENABLED",
                        "ImageSelectorType": "SERVER_TIMESTAMP",
                        "DestinationConfig": {
                            "Uri": "s3://kvs-images/retention-gate",
                            "DestinationRegion": "us-east-1"
                        },
                        "SamplingInterval": 3000,
                        "Format": "JPEG"
                    }
                })
            },
        },
        RetentionGated {
            case: "an image generation configuration cleared by a write carrying no structure",
            path: "/updateImageGenerationConfiguration",
            request: |_name, arn, _channel| serde_json::json!({ "StreamARN": arn }),
        },
        RetentionGated {
            case: "a channel's media storage enabled into the stream",
            path: "/updateMediaStorageConfiguration",
            request: |_name, arn, channel| {
                serde_json::json!({
                    "ChannelARN": channel,
                    "MediaStorageConfiguration": { "Status": "ENABLED", "StreamARN": arn }
                })
            },
        },
    ]
}

/// RULE: an operation that configures work over a stream's PERSISTED media — each of the
/// ones whose model declares `NoDataRetentionException` — refuses a stream retaining zero
/// hours of data with that error (HTTP 400) and writes nothing, and serves the same
/// request once the stream retains data.
///
/// The rows are [`retention_gated_writes`]; the two streams they run against are the two
/// ways a stream ends up retaining nothing — `DataRetentionInHours` sent as zero, and the
/// optional member left out of the create — and each is then taken off zero by
/// `UpdateDataRetention`, with the same requests replayed against it.
#[tokio::test]
async fn a_configuration_write_over_persisted_media_needs_the_stream_to_retain_data() {
    /// What this service answers with when the stream a configuration write names
    /// retains nothing, from [`kvs::state::ZERO_DATA_RETENTION_MESSAGE`].
    const ZERO_RETENTION: &str = "The stream data retention is set to 0 hours.";

    let router = harness();

    for (stream_case, name, created_with) in [
        (
            "DataRetentionInHours sent as zero",
            "retention-gate-zero",
            serde_json::json!({ "DataRetentionInHours": 0 }),
        ),
        (
            "DataRetentionInHours left out of the create",
            "retention-gate-absent",
            serde_json::json!({}),
        ),
    ] {
        let stream_arn = create_stream(&router, name, created_with).await;
        let channel_name = format!("{name}-channel");
        let channel_arn = create_channel(&router, &channel_name).await;
        poll_until_active(&router, name).await;
        poll_until_channel_active(&router, &channel_name).await;

        for write in retention_gated_writes() {
            let case = format!("{stream_case}: {}", write.case);
            let answer = call(
                &router,
                write.path,
                (write.request)(name, &stream_arn, &channel_arn),
            )
            .await;
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "NoDataRetentionException",
                "case {case:?}: expected NoDataRetentionException, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.message(),
                ZERO_RETENTION,
                "case {case:?}: expected Message {ZERO_RETENTION:?}, got {:?}",
                answer.body
            );
            assert_eq!(
                (answer.content_type.as_str(), answer.error_type.as_str()),
                (JSON_CONTENT_TYPE, "NoDataRetentionException"),
                "case {case:?}: expected the restJson1 error envelope, got {:?}",
                answer.body
            );
        }

        // Nothing a refused write carried reached the store: the two configurations read
        // back absent, the mapping list is empty, and the stream still has no edge
        // configuration at all — which is what makes that read the modeled 404.
        for (read_path, member) in [
            ("/describeNotificationConfiguration", "NotificationConfiguration"),
            ("/describeImageGenerationConfiguration", "ImageGenerationConfiguration"),
        ] {
            let answer = call(
                &router,
                read_path,
                serde_json::json!({ "StreamName": name }),
            )
            .await;
            assert!(
                answer.status == 200 && answer.reports_null(member),
                "case {stream_case:?}: expected {member} absent after the refusals, got {} {:?}",
                answer.status,
                answer.body
            );
        }
        let answer = call(
            &router,
            "/describeMappedResourceConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.body.get("MappedResourceConfigurationList"),
            Some(&serde_json::json!([])),
            "case {stream_case:?}: expected no mapped resource after the refusals, got {:?}",
            answer.body
        );
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (404, "StreamEdgeConfigurationNotFoundException"),
            "case {stream_case:?}: expected no edge configuration after the refusals, got {} {:?}",
            answer.status,
            answer.body
        );

        // The gate reads the stream's STORED retention, so taking the stream off zero is
        // what makes the very same requests served.
        let current_version = stream_version(&router, name).await;
        let answer = call(
            &router,
            "/updateDataRetention",
            serde_json::json!({
                "StreamName": name,
                "CurrentVersion": current_version,
                "Operation": "INCREASE_DATA_RETENTION",
                "DataRetentionChangeInHours": 1,
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {stream_case:?}: UpdateDataRetention failed with {} {:?}",
            answer.status, answer.body
        );
        poll_until_active(&router, name).await;

        for write in retention_gated_writes() {
            let case = format!("{stream_case} with one hour of retention: {}", write.case);
            let answer = call(
                &router,
                write.path,
                (write.request)(name, &stream_arn, &channel_arn),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected HTTP 200, got {} {:?}",
                answer.status, answer.body
            );
            if write.path == "/startEdgeConfigurationUpdate" {
                // A second submission inside the sync window is the modeled
                // `ResourceInUseException`, so the next row waits for the terminal sync
                // status this one is owed.
                poll_until_edge_synced(&router, name).await;
            }
        }

        // The accepted writes are in the store, read back through the operations that
        // report them.
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {stream_case:?}: expected the stored edge configuration, got {} {:?}",
            answer.status, answer.body
        );
        let answer = call(
            &router,
            "/describeMappedResourceConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        let mapped: Vec<String> = answer
            .body
            .get("MappedResourceConfigurationList")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("ARN").and_then(serde_json::Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            mapped,
            vec![channel_arn.clone()],
            "case {stream_case:?}: expected the channel mapped to the stream, got {:?}",
            answer.body
        );
    }
}

/// One stream whose stored edge configuration is deleted, as the deletion rule below
/// drives it.
struct EdgeDeletion {
    case: &'static str,
    /// The stream the row owns, so the rows do not interfere.
    name: &'static str,
    /// The configuration submitted for it. Every value satisfies its member's modeled
    /// constraint, so the boundary validator passes the request through to the rule under
    /// test.
    config: serde_json::Value,
    /// Whether the delete addresses the stream by `StreamARN` rather than `StreamName`:
    /// the rule is about the stream's configuration, not about how the stream is named.
    by_arn: bool,
    /// Whether the row waits for the submitted configuration to reach its terminal sync
    /// status before deleting it, so the rule is driven from both sync statuses a stored
    /// configuration can be in when the delete arrives.
    from_terminal_sync_status: bool,
}

/// The rows the edge-configuration deletion rule is driven over. They differ along which
/// identifier addresses the stream, which optional members of `EdgeConfig` the stored
/// configuration carries, and which sync status it is in when the delete arrives.
fn edge_deletions() -> Vec<EdgeDeletion> {
    vec![
        EdgeDeletion {
            case: "a configuration carrying every optional member, deleted while SYNCING",
            name: "edge-delete-full",
            config: serde_json::json!({
                "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/delete-hub-full",
                "RecorderConfig": {
                    "MediaSourceConfig": {
                        "MediaUriSecretArn":
                            "arn:aws:secretsmanager:us-east-1:000000000000:secret:camera",
                        "MediaUriType": "RTSP_URI"
                    },
                    "ScheduleConfig": {
                        "ScheduleExpression": "0 0 12 * * ?",
                        "DurationInSeconds": 120
                    }
                },
                "UploaderConfig": {
                    "ScheduleConfig": {
                        "ScheduleExpression": "0 30 * * * ?",
                        "DurationInSeconds": 3600
                    }
                },
                "DeletionConfig": {
                    "EdgeRetentionInHours": 24,
                    "LocalSizeConfig": {
                        "MaxLocalMediaSizeInMB": 128,
                        "StrategyOnFullSize": "DELETE_OLDEST_MEDIA"
                    },
                    "DeleteAfterUpload": true
                }
            }),
            by_arn: false,
            from_terminal_sync_status: false,
        },
        EdgeDeletion {
            case: "a configuration carrying only its required members, deleted by StreamARN",
            name: "edge-delete-minimal",
            config: serde_json::json!({
                "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/delete-hub-minimal",
                "RecorderConfig": {
                    "MediaSourceConfig": {
                        "MediaUriSecretArn":
                            "arn:aws:secretsmanager:us-east-1:000000000000:secret:file",
                        "MediaUriType": "FILE_URI"
                    }
                }
            }),
            by_arn: true,
            from_terminal_sync_status: false,
        },
        EdgeDeletion {
            case: "a configuration already in its terminal sync status",
            name: "edge-delete-synced",
            config: serde_json::json!({
                "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/delete-hub-synced",
                "RecorderConfig": {
                    "MediaSourceConfig": {
                        "MediaUriSecretArn":
                            "arn:aws:secretsmanager:us-east-1:000000000000:secret:synced",
                        "MediaUriType": "RTSP_URI"
                    }
                }
            }),
            by_arn: false,
            from_terminal_sync_status: true,
        },
    ]
}

/// Look at `DescribeEdgeConfiguration` until the stream `name` carries NO edge
/// configuration, which is what a completed deletion leaves behind: "When the deletion
/// process has completed successfully, the edge configuration is no longer accessible."
///
/// Condition-driven under the same generous deadline as [`poll_until_active`], so a
/// loaded host only takes longer rather than failing.
async fn poll_until_edge_deleted(router: &MultiServiceRouter, name: &str) -> Answer {
    let deadline = std::time::Instant::now() + ACTIVATION_DEADLINE;
    loop {
        let answer = call(
            router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        if answer.status != 200 {
            return answer;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the edge configuration of {name:?} was never removed: last read {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: `DeleteEdgeConfiguration` starts the ASYNCHRONOUS removal of the stored edge
/// configuration of the stream its `StreamName`/`StreamARN` pair names — the
/// configuration is reported in the non-terminal `DELETING` sync status until the clock
/// owes its removal, past which the stream carries none — and a stream that carries no
/// configuration is refused with `StreamEdgeConfigurationNotFoundException` (HTTP 404),
/// the same 404 the read of that state answers.
///
/// The rows differ as [`edge_deletions`] describes; the cases outside the table cover the
/// states around the window: a repeated delete inside it, a submission during it, the
/// 404 past it, and the submission AWS documents next ("To move an edge configuration
/// from one device to another, use DeleteEdgeConfiguration to delete the current edge
/// configuration. You can then invoke StartEdgeConfigurationUpdate with an updated Hub
/// Device ARN.").
#[tokio::test]
async fn deleting_an_edge_configuration_removes_it_on_the_clock() {
    let router = harness();
    let rows = edge_deletions();

    // Every stream is created first and then polled, so the rows wait on ONE activation
    // rather than one each. An edge configuration is only accepted for a stream that
    // retains media, hence the retention on the create.
    let mut arns: Vec<String> = Vec::new();
    for row in &rows {
        arns.push(
            create_stream(
                &router,
                row.name,
                serde_json::json!({ "DataRetentionInHours": 24 }),
            )
            .await,
        );
    }
    for row in &rows {
        poll_until_active(&router, row.name).await;
    }

    for (row, arn) in rows.iter().zip(&arns) {
        let case = row.case;
        let answer = call(
            &router,
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": row.name, "EdgeConfig": row.config }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: StartEdgeConfigurationUpdate failed with {} {:?}",
            answer.status, answer.body
        );
        if row.from_terminal_sync_status {
            poll_until_edge_synced(&router, row.name).await;
        }

        let selector = if row.by_arn {
            serde_json::json!({ "StreamARN": arn })
        } else {
            serde_json::json!({ "StreamName": row.name })
        };
        let before = stream_version(&router, row.name).await;
        let answer = call(&router, "/deleteEdgeConfiguration", selector.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the delete to be accepted, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body,
            serde_json::json!({}),
            "case {case:?}: DeleteEdgeConfigurationOutput models no members, got {:?}",
            answer.body
        );

        // The record changed, so its optimistic-concurrency token moved with it.
        let after = stream_version(&router, row.name).await;
        assert_ne!(
            after, before,
            "case {case:?}: expected a re-minted Version after the delete, got {after:?}"
        );

        // Read straight back: the deletion is asynchronous, so the caller observes the
        // configuration in the non-terminal status the delete put it in, with the stored
        // configuration still reported.
        let answer = call(
            &router,
            "/describeEdgeConfiguration",
            serde_json::json!({ "StreamName": row.name }),
        )
        .await;
        assert_eq!(
            (
                answer.status,
                answer.body.get("SyncStatus").and_then(serde_json::Value::as_str)
            ),
            (200, Some("DELETING")),
            "case {case:?}: expected the configuration reported DELETING, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body.get("EdgeConfig"),
            Some(&row.config),
            "case {case:?}: expected the stored EdgeConfig while it is DELETING, got {:?}",
            answer.body
        );

        // A repeated delete inside the window asks for the deletion already running: it
        // is accepted, and writes nothing, so the token stays where the first one left it.
        let answer = call(&router, "/deleteEdgeConfiguration", selector.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected a repeated delete to be accepted, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            stream_version(&router, row.name).await,
            after,
            "case {case:?}: a repeated delete writes nothing, so the Version stays {after:?}"
        );

        // A submission during the deletion is refused: the configuration has not reached
        // a terminal sync status yet.
        let answer = call(
            &router,
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": row.name, "EdgeConfig": row.config }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: expected a submission during the deletion to be refused, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // The clock, not a reader, is what completes the deletion.
    for (row, arn) in rows.iter().zip(&arns) {
        let case = row.case;
        let answer = poll_until_edge_deleted(&router, row.name).await;
        assert_edge_configuration_not_found(&answer, case, "a read past the deletion");

        // The configuration is gone, so the delete of it is the same 404 the read is.
        let selector = if row.by_arn {
            serde_json::json!({ "StreamARN": arn })
        } else {
            serde_json::json!({ "StreamName": row.name })
        };
        let answer = call(&router, "/deleteEdgeConfiguration", selector).await;
        assert_edge_configuration_not_found(&answer, case, "a delete past the deletion");

        // "You can then invoke StartEdgeConfigurationUpdate with an updated Hub Device
        // ARN": the slot the deletion freed takes a new configuration.
        let moved = serde_json::json!({
            "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/moved-hub",
            "RecorderConfig": {
                "MediaSourceConfig": {
                    "MediaUriSecretArn":
                        "arn:aws:secretsmanager:us-east-1:000000000000:secret:moved",
                    "MediaUriType": "RTSP_URI"
                }
            }
        });
        let answer = call(
            &router,
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": row.name, "EdgeConfig": moved }),
        )
        .await;
        assert_eq!(
            (
                answer.status,
                answer.body.get("SyncStatus").and_then(serde_json::Value::as_str)
            ),
            (200, Some("SYNCING")),
            "case {case:?}: expected a new configuration to be accepted past the deletion, got \
             {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body.get("EdgeConfig"),
            Some(&moved),
            "case {case:?}: expected the newly submitted EdgeConfig back, got {:?}",
            answer.body
        );
    }

    // A stream that never had a configuration is the same 404 as one whose configuration
    // was deleted, and an unresolvable selector pair is refused before that state is read
    // at all — the two refusals a client tells apart by their code.
    let absent_config_arn = create_stream(
        &router,
        "edge-delete-never-configured",
        serde_json::json!({ "DataRetentionInHours": 2 }),
    )
    .await;
    let answer = call(
        &router,
        "/deleteEdgeConfiguration",
        serde_json::json!({ "StreamName": "edge-delete-never-configured" }),
    )
    .await;
    assert_edge_configuration_not_found(&answer, "a stream that was never configured", "a delete");

    // (case, the request, the expected status and code, the expected Message)
    let selector_cases: Vec<(&str, serde_json::Value, (u16, &str), &str)> = vec![
        (
            "both identifiers",
            serde_json::json!({
                "StreamName": "edge-delete-never-configured",
                "StreamARN": absent_config_arn.clone(),
            }),
            (400, "InvalidArgumentException"),
            "One of StreamName or StreamARN must be provided, but not both.",
        ),
        (
            "neither identifier",
            serde_json::json!({}),
            (400, "InvalidArgumentException"),
            "One of StreamName or StreamARN must be provided, but not both.",
        ),
        (
            "a well-formed ARN naming no stored stream",
            serde_json::json!({ "StreamARN": absent_stream_arn(&absent_config_arn) }),
            (404, "ResourceNotFoundException"),
            "The requested stream is not found or not active.",
        ),
        (
            "a name naming no stored stream",
            serde_json::json!({ "StreamName": "edge-delete-absent" }),
            (404, "ResourceNotFoundException"),
            "The requested stream is not found or not active.",
        ),
    ];
    for (case, request, (status, code), message) in selector_cases {
        let answer = call(&router, "/deleteEdgeConfiguration", request).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (status, code),
            "case {case:?}: expected {status} {code}, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.message(),
            message,
            "case {case:?}: expected Message {message:?}, got {:?}",
            answer.body
        );
    }
}

/// Assert `answer` is the refusal a stream carrying no edge configuration gets: HTTP 404,
/// `StreamEdgeConfigurationNotFoundException`, this service's one sentence for the class
/// (from [`kvs::state::EDGE_CONFIGURATION_NOT_FOUND_MESSAGE`]) and the `restJson1` error
/// envelope.
fn assert_edge_configuration_not_found(answer: &Answer, case: &str, read: &str) {
    /// What this service says when the stream exists and carries no edge configuration.
    const NOT_FOUND: &str = "No edge configuration exist for the stream";

    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (404, "StreamEdgeConfigurationNotFoundException"),
        "case {case:?} on {read:?}: expected 404 StreamEdgeConfigurationNotFoundException, got {} \
         {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.message(),
        NOT_FOUND,
        "case {case:?} on {read:?}: expected Message {NOT_FOUND:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        (answer.content_type.as_str(), answer.error_type.as_str()),
        (JSON_CONTENT_TYPE, "StreamEdgeConfigurationNotFoundException"),
        "case {case:?} on {read:?}: the restJson1 error envelope, got {:?}",
        answer.body
    );
}

/// The account and region every `HubDeviceArn` in the edge-agent listing cases names an
/// IoT thing under, in the one form `HubDeviceArn`'s modeled `@pattern`
/// `^arn:[a-z\d-]+:iot:[a-z0-9-]+:[0-9]+:thing/[a-zA-Z0-9_.-]+$` accepts — so the
/// boundary validator is the oracle for the pattern rather than this file.
const HUB_DEVICE_ARN_PREFIX: &str = "arn:aws:iot:us-east-1:000000000000:thing/";

/// An `EdgeConfig` naming the hub device `hub_device_arn`, recording from a source of
/// `media_uri_type`. Every value satisfies its member's modeled constraint
/// (`MediaUriSecretArn`'s Secrets Manager pattern, `MediaUriType`'s enum), so the
/// boundary validator passes the request through to the rule under test.
fn edge_config_on(hub_device_arn: &str, media_uri_type: &str) -> serde_json::Value {
    serde_json::json!({
        "HubDeviceArn": hub_device_arn,
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn":
                    "arn:aws:secretsmanager:us-east-1:000000000000:secret:edge-list",
                "MediaUriType": media_uri_type
            }
        }
    })
}

/// Create a stream that retains data (which an edge-configuration submission requires),
/// wait for it to be `ACTIVE`, and submit `config` for it.
async fn store_edge_configuration(
    router: &MultiServiceRouter,
    name: &str,
    config: &serde_json::Value,
) {
    create_stream(
        router,
        name,
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;
    poll_until_active(router, name).await;
    let answer = call(
        router,
        "/startEdgeConfigurationUpdate",
        serde_json::json!({ "StreamName": name, "EdgeConfig": config }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {name:?}: StartEdgeConfigurationUpdate failed with {:?}",
        answer.body
    );
}

/// One page of `ListEdgeAgentConfigurations` for `hub_device_arn`, resumed at `token`
/// when there is one and bounded by `max_results` when the row names one.
async fn list_edge_agent_configurations(
    router: &MultiServiceRouter,
    hub_device_arn: &str,
    max_results: Option<i64>,
    token: Option<&str>,
) -> Answer {
    let mut request = serde_json::json!({ "HubDeviceArn": hub_device_arn });
    if let Some(object) = request.as_object_mut() {
        if let Some(bound) = max_results {
            object.insert("MaxResults".to_string(), serde_json::json!(bound));
        }
        if let Some(token) = token {
            object.insert("NextToken".to_string(), serde_json::json!(token));
        }
    }
    call(router, "/listEdgeAgentConfigurations", request).await
}

/// The `StreamName` of every item of an `EdgeConfigs` list, in the order the listing
/// returned them.
fn listed_stream_names(answer: &Answer) -> Vec<String> {
    answer
        .body
        .get("EdgeConfigs")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("StreamName").and_then(serde_json::Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: `ListEdgeAgentConfigurations` reports the stored edge configurations whose own
/// `EdgeConfig.HubDeviceArn` is the one the request names — every one of them, and
/// nothing else — each carrying the same state `DescribeEdgeConfiguration` reports for
/// that stream.
///
/// The rows differ along how many configurations the named hub device holds (none, one,
/// several), and the store also holds a stream carrying no edge configuration at all, so
/// a listing that returned every stream would fail on each row.
#[tokio::test]
async fn edge_agent_configurations_are_listed_for_the_hub_device_they_name() {
    let router = harness();

    let hub_with_three = format!("{HUB_DEVICE_ARN_PREFIX}list-hub-three");
    let hub_with_one = format!("{HUB_DEVICE_ARN_PREFIX}list-hub-one");
    let hub_with_none = format!("{HUB_DEVICE_ARN_PREFIX}list-hub-none");

    // (the stream, the hub device its edge configuration names, the source type it
    // records from) — created out of name order, so the listing's own order is not the
    // order of submission.
    let stored: &[(&str, &String, &str)] = &[
        ("list-edge-charlie", &hub_with_three, "RTSP_URI"),
        ("list-edge-alpha", &hub_with_three, "FILE_URI"),
        ("list-edge-bravo", &hub_with_one, "RTSP_URI"),
        ("list-edge-delta", &hub_with_three, "RTSP_URI"),
    ];
    for (name, hub, media_uri_type) in stored {
        store_edge_configuration(&router, name, &edge_config_on(hub, media_uri_type)).await;
    }
    // A stream of its own, with no edge configuration: it belongs to no hub device, so no
    // listing may report it.
    create_stream(
        &router,
        "list-edge-unconfigured",
        serde_json::json!({ "DataRetentionInHours": 24 }),
    )
    .await;

    // (case, the hub device the request names, the streams whose configurations it holds)
    let rows: Vec<(&str, &String, Vec<&str>)> = vec![
        (
            "a hub device holding several configurations",
            &hub_with_three,
            vec!["list-edge-alpha", "list-edge-charlie", "list-edge-delta"],
        ),
        (
            "a hub device holding one configuration",
            &hub_with_one,
            vec!["list-edge-bravo"],
        ),
        (
            "a hub device holding none",
            &hub_with_none,
            Vec::new(),
        ),
    ];

    for (case, hub, expected) in &rows {
        let answer = list_edge_agent_configurations(&router, hub, None, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?}",
            answer.status, answer.body
        );
        let listed = listed_stream_names(&answer);
        assert_eq!(
            listed, *expected,
            "case {case:?}: expected the configurations of that hub device, got {listed:?} \
             in {:?}",
            answer.body
        );
        // Everything fits in one page here, so the listing issues no resume token — and
        // the member is JSON `null` rather than an absent key.
        assert!(
            answer.reports_null("NextToken"),
            "case {case:?}: expected NextToken null on a single-page listing, got {:?}",
            answer.body
        );

        // Each item carries the state the per-stream read reports for the same stream,
        // which is what makes the listing a read of the ONE stored configuration.
        for name in expected {
            let described = call(
                &router,
                "/describeEdgeConfiguration",
                serde_json::json!({ "StreamName": name }),
            )
            .await;
            let item = answer
                .body
                .get("EdgeConfigs")
                .and_then(serde_json::Value::as_array)
                .and_then(|items| {
                    items.iter().find(|item| {
                        item.get("StreamName").and_then(serde_json::Value::as_str) == Some(name)
                    })
                })
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {name:?} is listed: {:?}", answer.body)
                });
            for member in [
                "StreamARN",
                "CreationTime",
                "LastUpdatedTime",
                "SyncStatus",
                "EdgeConfig",
            ] {
                assert_eq!(
                    item.get(member),
                    described.body.get(member),
                    "case {case:?}, stream {name:?}: expected the listed {member} to be the \
                     stored one, got {:?} against {:?}",
                    item.get(member),
                    described.body.get(member)
                );
            }
            // Nothing has failed, so the item describes no failure.
            assert!(
                item.get("FailedStatusDetails")
                    .is_none_or(serde_json::Value::is_null),
                "case {case:?}, stream {name:?}: expected no FailedStatusDetails, got {item:?}"
            );
        }
    }

    // The unconfigured stream is in no listing at all.
    for (case, hub, _) in &rows {
        let listed = listed_stream_names(&list_edge_agent_configurations(&router, hub, None, None).await);
        assert!(
            !listed.contains(&"list-edge-unconfigured".to_string()),
            "case {case:?}: a stream with no edge configuration belongs to no hub device, \
             got {listed:?}"
        );
    }

    // The sync status in the listing is the live one: every configuration above was just
    // submitted, so each reported SYNCING, and once the clock owes the terminal status
    // the SAME listing reports that instead.
    for (name, _, _) in stored {
        poll_until_edge_synced(&router, name).await;
    }
    let settled = list_edge_agent_configurations(&router, &hub_with_three, None, None).await;
    let statuses: Vec<String> = settled
        .body
        .get("EdgeConfigs")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("SyncStatus").and_then(serde_json::Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        statuses,
        vec![kvs::state::SYNC_STATUS_IN_SYNC.to_string(); 3],
        "case \"a settled hub device\": expected every listed SyncStatus to be the terminal \
         one, got {:?}",
        settled.body
    );
}

/// RULE: the listing is paginated — one call returns at most `MaxResults` items (the
/// documented default when the request names none) and a `NextToken` only while
/// configurations are left over, and walking the tokens returns every configuration of
/// the hub device exactly once; a token the listing never issued is refused as an invalid
/// argument.
///
/// The rows differ along the page bound: absent (the documented default), the modeled
/// minimum, an intermediate one, and the modeled maximum, which exceeds the stored set.
#[tokio::test]
async fn an_edge_agent_configuration_listing_paginates_by_max_results() {
    let router = harness();

    let hub = format!("{HUB_DEVICE_ARN_PREFIX}page-hub");
    // Six configurations: one more than the default page of 5 that
    // `ListEdgeAgentConfigurationsInput$MaxResults` documents, so the default paginates.
    let names: Vec<String> = (0..6).map(|index| format!("page-edge-{index}")).collect();
    for name in &names {
        store_edge_configuration(&router, name, &edge_config_on(&hub, "RTSP_URI")).await;
    }

    // (case, the bound the request names, the most items one page may carry)
    let rows: &[(&str, Option<i64>, usize)] = &[
        ("no MaxResults, the documented default of 5", None, 5),
        ("the modeled minimum page bound", Some(1), 1),
        ("an intermediate page bound", Some(2), 2),
        ("the modeled maximum page bound", Some(10), 10),
    ];

    for (case, max_results, bound) in rows {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One page per configuration is the most a correct walk can take; the guard is
        // what turns a listing that never terminates into a failure rather than a hang.
        for page in 0..=names.len() {
            let answer =
                list_edge_agent_configurations(&router, &hub, *max_results, token.as_deref()).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}, page {page}: expected HTTP 200, got {} {:?}",
                answer.status, answer.body
            );
            let listed = listed_stream_names(&answer);
            assert!(
                listed.len() <= *bound,
                "case {case:?}, page {page}: expected at most {bound} items, got {listed:?}"
            );
            walked.extend(listed);
            token = answer
                .body
                .get("NextToken")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            if token.is_none() {
                assert!(
                    answer.reports_null("NextToken"),
                    "case {case:?}, page {page}: expected NextToken null on the last page, got \
                     {:?}",
                    answer.body
                );
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the walk did not end within {} pages, last token {token:?}",
            names.len() + 1
        );
        assert_eq!(
            walked, names,
            "case {case:?}: expected every configuration of the hub device exactly once, got \
             {walked:?}"
        );
    }

    // A token this listing never issued is not a resume point: it satisfies `NextToken`'s
    // modeled pattern (it is base64), so it reaches the handler and is refused there.
    let answer = list_edge_agent_configurations(
        &router,
        &hub,
        None,
        Some(&aws_smithy_types::base64::encode("not-a-token-this-listing-minted")),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "InvalidArgumentException"),
        "case \"a NextToken this listing never issued\": expected a 400 invalid argument, got \
         {} {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.message(),
        "The NextToken provided is not valid.",
        "case \"a NextToken this listing never issued\": got {:?}",
        answer.body
    );
}

/// Assert `answer` is the refusal every stream mutation of a non-`ACTIVE` stream gets:
/// HTTP 400, `ResourceInUseException`, and this service's one fixed sentence for the
/// class — which names neither the stream nor its status, so it discloses nothing of
/// the store.
fn assert_refused_as_in_use(answer: &Answer, case: &str, status_when_written: &str) {
    /// What this service says when the stream a mutation names is not `ACTIVE`, from
    /// [`kvs::state::STREAM_NOT_ACTIVE_MESSAGE`].
    const NOT_ACTIVE: &str = "The requested stream is not active.";

    assert_eq!(
        answer.status, 400,
        "case {case:?} on a {status_when_written} stream: expected HTTP 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "ResourceInUseException",
        "case {case:?} on a {status_when_written} stream: got {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        NOT_ACTIVE,
        "case {case:?} on a {status_when_written} stream: expected Message \
         {NOT_ACTIVE:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        (answer.content_type.as_str(), answer.error_type.as_str()),
        (JSON_CONTENT_TYPE, "ResourceInUseException"),
        "case {case:?} on a {status_when_written} stream: the restJson1 error envelope, \
         got {:?}",
        answer.body
    );
}

/// The `DefaultStorageTier` a stream reports while neither its create nor any update
/// named one, from [`kvs::state::DEFAULT_STORAGE_TIER`].
const DEFAULT_TIER: &str = "HOT";

/// The non-terminal `Status` an asynchronous update of a stream's stored configuration
/// leaves the record in, from [`kvs::state::STATUS_UPDATING`] via
/// `smithy_query(query="shape", shape="Status")`.
const UPDATING: &str = "UPDATING";

/// What this service says when a stream mutation's `CurrentVersion` is not the stored
/// one, from [`kvs::state::STREAM_VERSION_MISMATCH_MESSAGE`].
const STREAM_VERSION_MISMATCH: &str =
    "The provided stream version does not match the existing stream version.";

/// One row of the storage-tier table below: a stream created carrying the tier
/// `created` (or no storage configuration at all), then moved through `tiers` in order
/// by one `UpdateStreamStorageConfiguration` each.
struct TierWrite {
    case: &'static str,
    /// The `DefaultStorageTier` the create call names, or `None` for a create that
    /// carries no `StreamStorageConfiguration` at all.
    created: Option<&'static str>,
    /// Whether the updates address the stream by `StreamARN` rather than by
    /// `StreamName`, so the rule is exercised over both halves of the identifier pair
    /// this write accepts.
    by_arn: bool,
    /// The tiers written, in order.
    tiers: &'static [&'static str],
}

/// The update request one row sends: the identifier the row addresses the stream by, the
/// `CurrentVersion` it quotes, and the tier it writes.
fn tier_write_request(
    row: &TierWrite,
    name: &str,
    arn: &str,
    version: &str,
    tier: &str,
) -> serde_json::Value {
    let mut request = serde_json::json!({
        "CurrentVersion": version,
        "StreamStorageConfiguration": { "DefaultStorageTier": tier }
    });
    if let Some(target) = request.as_object_mut() {
        let (member, value) = if row.by_arn {
            ("StreamARN", arn)
        } else {
            ("StreamName", name)
        };
        target.insert(
            member.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
    request
}

/// Assert `DescribeStreamStorageConfiguration` reports `expected` as the stored tier of
/// the stream `name`, together with the identifier pair of the record it read.
async fn assert_reported_tier(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    expected: &str,
) {
    let answer = call(
        router,
        "/describeStreamStorageConfiguration",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the storage-configuration read of {name:?}: got {} {:?}",
        answer.status, answer.body
    );
    let reported = answer
        .body
        .get("StreamStorageConfiguration")
        .and_then(|configuration| configuration.get("DefaultStorageTier"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected DefaultStorageTier {expected:?}, got {reported:?} in {:?}",
        answer.body
    );
    assert_eq!(
        answer.body.get("StreamName").and_then(serde_json::Value::as_str),
        Some(name),
        "case {case:?}: expected the read to name the stream it reported, got {:?}",
        answer.body
    );
}

/// RULE: `UpdateStreamStorageConfiguration` REPLACES the addressed stream's stored
/// storage configuration with the one the request carries — `DefaultStorageTier` is that
/// structure's one `@required` member — once the `CurrentVersion` it quotes is the
/// record's own, and that configuration is what `DescribeStreamStorageConfiguration`
/// reports from then on; the write re-mints the record's `Version`, so the token the call
/// quoted no longer satisfies the guard.
///
/// The rows differ along the tier written (every value of the modeled enum), the tier the
/// stream carried before the write (one its create named, the default of a create that
/// named none, and one an earlier update wrote), whether the request addresses the stream
/// by `StreamName` or by `StreamARN`, and how many updates one stream takes.
#[tokio::test]
async fn a_storage_tier_write_reads_back_and_is_guarded_by_the_stored_version() {
    let router = harness();

    let rows: &[TierWrite] = &[
        TierWrite {
            case: "a stream created with no storage configuration, moved to WARM and back",
            created: None,
            by_arn: false,
            tiers: &["WARM", "HOT"],
        },
        TierWrite {
            case: "a stream created HOT, moved to WARM by StreamARN",
            created: Some("HOT"),
            by_arn: true,
            tiers: &["WARM"],
        },
        TierWrite {
            case: "a stream created WARM, rewritten WARM and then moved to HOT",
            created: Some("WARM"),
            by_arn: false,
            tiers: &["WARM", "HOT"],
        },
        TierWrite {
            case: "a stream created WARM, moved to HOT by StreamARN",
            created: Some("WARM"),
            by_arn: true,
            tiers: &["HOT"],
        },
    ];

    // The catalog the rows span is `DefaultStorageTier`'s whole modeled value set
    // (`kvs::ops::types::DEFAULT_STORAGE_TIER_VALUES`, from
    // `smithy_query(query="shape", shape="DefaultStorageTier")`), so a value the model
    // gains cannot leave this table covering a subset of it.
    for tier in kvs::ops::types::DEFAULT_STORAGE_TIER_VALUES {
        assert!(
            rows.iter().any(|row| row.tiers.contains(tier)),
            "case \"the modeled tier catalog\": no row writes {tier:?}, of {:?}",
            kvs::ops::types::DEFAULT_STORAGE_TIER_VALUES
        );
    }

    for (index, row) in rows.iter().enumerate() {
        let name = format!("storage-tier-{index}");
        let created = match row.created {
            Some(tier) => {
                serde_json::json!({ "StreamStorageConfiguration": { "DefaultStorageTier": tier } })
            }
            None => serde_json::json!({}),
        };
        let arn = create_stream(&router, &name, created).await;
        poll_until_active(&router, &name).await;

        // The tier the stream starts from: the one its create named, or the default a
        // stream created without a storage configuration reports.
        assert_reported_tier(
            &router,
            row.case,
            &name,
            row.created.unwrap_or(DEFAULT_TIER),
        )
        .await;

        for tier in row.tiers {
            let version = stream_version(&router, &name).await;
            let answer = call(
                &router,
                "/updateStreamStorageConfiguration",
                tier_write_request(row, &name, &arn, &version, tier),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {:?} writing {tier:?}: expected HTTP 200, got {} {:?}",
                row.case, answer.status, answer.body
            );

            // The write is in the store, read back through the operation that reports it.
            assert_reported_tier(&router, row.case, &name, tier).await;

            // "UpdateStreamStorageConfiguration is an asynchronous operation", so the
            // record is left in the non-terminal `UPDATING` status whose move back to
            // `ACTIVE` the clock owes — read here inside that window, which
            // [`kvs::state::STREAM_STORAGE_UPDATE_SPAN`] opens, and never a status a
            // create or a delete owns.
            let status = call(
                &router,
                "/describeStream",
                serde_json::json!({ "StreamName": &name }),
            )
            .await
            .body
            .get("StreamInfo")
            .and_then(|info| info.get("Status"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
            assert_eq!(
                status, UPDATING,
                "case {:?} writing {tier:?}: expected the record in {UPDATING}, got {status:?}",
                row.case
            );
            poll_until_active(&router, &name).await;

            // The record changed, so its optimistic-concurrency token is re-minted: the
            // version this write quoted is a stale read from here on, and the refused
            // retry writes nothing.
            let reminted = stream_version(&router, &name).await;
            assert_ne!(
                reminted, version,
                "case {:?} writing {tier:?}: expected a re-minted Version",
                row.case
            );
            assert_modeled_version(row.case, &reminted);
            let stale = call(
                &router,
                "/updateStreamStorageConfiguration",
                tier_write_request(row, &name, &arn, &version, DEFAULT_TIER),
            )
            .await;
            assert_stale_version_refused(&stale, row.case, STREAM_VERSION_MISMATCH);
            assert_reported_tier(&router, row.case, &name, tier).await;
        }

        // The last write is what the stream carries at the end of the row.
        let last = row
            .tiers
            .last()
            .copied()
            .unwrap_or(DEFAULT_TIER);
        assert_reported_tier(&router, row.case, &name, last).await;
    }
}

/// RULE: a storage-configuration write is served only for the ONE stream the request
/// identifies and only while that record is `ACTIVE` — a `StreamName`/`StreamARN` pair
/// naming neither or both is the modeled `InvalidArgumentException` (400), a well-formed
/// identifier for no stored stream `ResourceNotFoundException` (404), and a stream in a
/// non-terminal status `ResourceInUseException` (400) — and no refusal writes.
///
/// The rows differ along which half of the identifier pair is wrong (absent, duplicated,
/// unknown by name, unknown by ARN) and, for the status gate, along which non-terminal
/// status the addressed record is in.
#[tokio::test]
async fn a_storage_tier_write_is_refused_for_an_unresolvable_or_non_active_stream() {
    /// What this service says when a request did not name exactly one identifier of the
    /// stream it addresses, from [`kvs::state::STREAM_IDENTIFIER_MESSAGE`].
    const IDENTIFIER: &str = "One of StreamName or StreamARN must be provided, but not both.";
    /// What this service says when the stream an operation names is not in the store,
    /// from [`kvs::state::STREAM_NOT_FOUND_MESSAGE`].
    const NOT_FOUND: &str = "The requested stream is not found or not active.";

    let router = harness();
    let name = "storage-tier-refusals";
    let arn = create_stream(
        &router,
        name,
        serde_json::json!({ "StreamStorageConfiguration": { "DefaultStorageTier": "WARM" } }),
    )
    .await;
    poll_until_active(&router, name).await;
    let version = stream_version(&router, name).await;
    let absent = absent_stream_arn(&arn);

    // (case, the identifier members the request carries, expected status, code, message)
    let rows: Vec<(&str, serde_json::Value, u16, &str, &str)> = vec![
        (
            "a request naming neither identifier",
            serde_json::json!({}),
            400,
            "InvalidArgumentException",
            IDENTIFIER,
        ),
        (
            "a request naming both identifiers",
            serde_json::json!({ "StreamName": name, "StreamARN": &arn }),
            400,
            "InvalidArgumentException",
            IDENTIFIER,
        ),
        (
            "a StreamName nothing created",
            serde_json::json!({ "StreamName": "storage-tier-absent" }),
            404,
            "ResourceNotFoundException",
            NOT_FOUND,
        ),
        (
            "a StreamARN nothing created",
            serde_json::json!({ "StreamARN": &absent }),
            404,
            "ResourceNotFoundException",
            NOT_FOUND,
        ),
    ];

    for (case, identifier, status, code, message) in rows {
        let mut request = serde_json::json!({
            "CurrentVersion": &version,
            "StreamStorageConfiguration": { "DefaultStorageTier": "HOT" }
        });
        if let (Some(target), Some(source)) = (request.as_object_mut(), identifier.as_object()) {
            for (member, value) in source {
                target.insert(member.clone(), value.clone());
            }
        }
        let answer = call(&router, "/updateStreamStorageConfiguration", request).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (status, code),
            "case {case:?}: expected HTTP {status} {code}, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.message(),
            message,
            "case {case:?}: expected Message {message:?}, got {:?}",
            answer.body
        );
        assert_eq!(
            (answer.content_type.as_str(), answer.error_type.as_str()),
            (JSON_CONTENT_TYPE, code),
            "case {case:?}: the restJson1 error envelope, got {:?}",
            answer.body
        );
    }

    // No refusal wrote: the stream still carries the tier its create named.
    assert_reported_tier(&router, "the refused writes", name, "WARM").await;

    // The status gate, on each non-terminal status a stream record carries: the one a
    // create leaves it in, and the one a delete leaves it in while its removal is owed.
    let creating = "storage-tier-creating";
    let creating_arn = create_stream(&router, creating, serde_json::json!({})).await;
    let answer = call(
        &router,
        "/updateStreamStorageConfiguration",
        serde_json::json!({
            "StreamARN": &creating_arn,
            "CurrentVersion": stream_version(&router, creating).await,
            "StreamStorageConfiguration": { "DefaultStorageTier": "WARM" }
        }),
    )
    .await;
    assert_refused_as_in_use(&answer, "a storage-tier write", "CREATING");
    poll_until_active(&router, creating).await;
    assert_reported_tier(&router, "a refused write on a CREATING stream", creating, DEFAULT_TIER)
        .await;

    let deleting_version = stream_version(&router, name).await;
    let answer = call(
        &router,
        "/deleteStream",
        serde_json::json!({ "StreamARN": &arn, "CurrentVersion": &deleting_version }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the delete that marks the stream for deletion\": got {} {:?}",
        answer.status, answer.body
    );
    let answer = call(
        &router,
        "/updateStreamStorageConfiguration",
        serde_json::json!({
            "StreamName": name,
            "CurrentVersion": &deleting_version,
            "StreamStorageConfiguration": { "DefaultStorageTier": "HOT" }
        }),
    )
    .await;
    assert_refused_as_in_use(&answer, "a storage-tier write", "DELETING");
    assert_reported_tier(&router, "a refused write on a DELETING stream", name, "WARM").await;
}

/// One row of the transient-status table below: how a stream reaches a `Status` other
/// than `ACTIVE`, and what its record carries when the edge-configuration submission
/// lands on it.
struct TransientStream {
    case: &'static str,
    /// The `Status` the record carries when the submission lands, from
    /// `smithy_query(query="shape", shape="Status")` — one of the three a stream record
    /// holds while the clock still owes it an outcome.
    status: &'static str,
    /// Whether an edge configuration is stored (while the stream is still `ACTIVE`, the
    /// one status that write is served in) before the row drives the record into
    /// [`Self::status`].
    seeded: bool,
    /// Whether the stored configuration's own deletion is started as well, so the
    /// SYNC-status interlock would refuse the submission too: the row then pins WHICH of
    /// the two conditions the handler reports.
    edge_deleting: bool,
    /// Whether the submission addresses the stream by `StreamARN` rather than by
    /// `StreamName`, so the rule is exercised over both halves of the identifier pair.
    by_arn: bool,
}

/// The three transient statuses a stream record carries, each with the call that leaves
/// it there: `CreateStream` ("an asynchronous operation"),
/// `UpdateStreamStorageConfiguration` ("is an asynchronous operation") and `DeleteStream`
/// ("marks the stream for deletion"). The rows differ along that status, along whether
/// the stream already carries an edge configuration, along whether that configuration is
/// itself in a non-terminal sync status, and along which identifier the submission names.
fn transient_streams() -> Vec<TransientStream> {
    vec![
        TransientStream {
            case: "a submission for a stream still being created",
            status: "CREATING",
            seeded: false,
            edge_deleting: false,
            by_arn: false,
        },
        TransientStream {
            case: "a submission for a stream whose storage configuration is being rewritten",
            status: "UPDATING",
            seeded: true,
            edge_deleting: false,
            by_arn: true,
        },
        TransientStream {
            case: "a submission for a stream marked for deletion, whose configuration is \
                   being deleted too",
            status: "DELETING",
            seeded: true,
            edge_deleting: true,
            by_arn: false,
        },
    ]
}

/// RULE: a write of a stream's stored state is served only while the stream RECORD is
/// `ACTIVE`; in every status the clock still owes an outcome for, the write is the
/// modeled `ResourceInUseException` (HTTP 400) with this service's one non-active
/// sentence, and the record is left exactly as it was. For
/// `StartEdgeConfigurationUpdate` that gate is on the stream's own `Status`, read BEFORE
/// the configuration's `SyncStatus` interlock, so a stream whose removal or update is
/// under way is answered about the record rather than about the configuration — and no
/// configuration is stored on a record on its way out of the store.
///
/// The rows are [`transient_streams`]: the three transient statuses, over both halves of
/// the identifier pair, with and without a stored configuration, and with one row whose
/// configuration is in a non-terminal sync status as well.
#[tokio::test]
async fn an_edge_configuration_submission_reads_the_stream_status_before_the_sync_status() {
    let router = harness();

    for row in transient_streams() {
        let name = format!("edge-status-{}", row.status.to_ascii_lowercase());
        // The configuration already stored, and the DIFFERENT one the refused submission
        // carries: a wrongly accepted write would therefore be visible in the read-back.
        let stored = edge_config_on(
            &format!("{HUB_DEVICE_ARN_PREFIX}stored-{}", row.status.to_ascii_lowercase()),
            "RTSP_URI",
        );
        let submitted = edge_config_on(
            &format!("{HUB_DEVICE_ARN_PREFIX}submitted-{}", row.status.to_ascii_lowercase()),
            "FILE_URI",
        );

        // A stream that retains data, so the retention gate cannot be what refuses the
        // submission.
        let arn = create_stream(
            &router,
            &name,
            serde_json::json!({ "DataRetentionInHours": 24 }),
        )
        .await;

        // The `CREATING` row does NOT wait: the window it submits in is the one
        // [`kvs::state::STREAM_ACTIVATION_SPAN`] leaves open, so the calls that follow
        // are the only work between the create and the submission. The other two rows
        // open their own window with the call that drives the record into the status, and
        // the spans those calls set ([`kvs::state::STREAM_STORAGE_UPDATE_SPAN`],
        // [`kvs::state::STREAM_DELETION_SPAN`], [`kvs::state::EDGE_DELETION_SPAN`]) are
        // what the refusal and its read-backs run inside.
        if row.status != "CREATING" {
            poll_until_active(&router, &name).await;
        }

        if row.seeded {
            let answer = call(
                &router,
                "/startEdgeConfigurationUpdate",
                serde_json::json!({ "StreamName": &name, "EdgeConfig": &stored }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {:?}: the seeding submission of an ACTIVE stream: got {} {:?}",
                row.case, answer.status, answer.body
            );
            // Past the terminal sync status, so the configuration's own interlock is not
            // what the rows without `edge_deleting` are refused on.
            poll_until_edge_synced(&router, &name).await;
        }

        if row.edge_deleting {
            let answer = call(
                &router,
                "/deleteEdgeConfiguration",
                serde_json::json!({ "StreamName": &name }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {:?}: the delete that starts the configuration's removal: got {} {:?}",
                row.case, answer.status, answer.body
            );
        }

        // Drive the record into the transient status the row names.
        match row.status {
            "CREATING" => {}
            "UPDATING" => {
                let answer = call(
                    &router,
                    "/updateStreamStorageConfiguration",
                    serde_json::json!({
                        "StreamARN": &arn,
                        "CurrentVersion": stream_version(&router, &name).await,
                        "StreamStorageConfiguration": { "DefaultStorageTier": "WARM" }
                    }),
                )
                .await;
                assert_eq!(
                    answer.status, 200,
                    "case {:?}: the storage-tier write of the ACTIVE stream: got {} {:?}",
                    row.case, answer.status, answer.body
                );
            }
            "DELETING" => {
                let answer = call(
                    &router,
                    "/deleteStream",
                    serde_json::json!({ "StreamARN": &arn }),
                )
                .await;
                assert_eq!(
                    answer.status, 200,
                    "case {:?}: the delete that marks the stream for deletion: got {} {:?}",
                    row.case, answer.status, answer.body
                );
            }
            other => panic!("case {:?}: unhandled transient status {other:?}", row.case),
        }

        if row.edge_deleting {
            // The configuration really is in a non-terminal sync status when the
            // submission lands, so this row has BOTH conditions true at once.
            let answer = call(
                &router,
                "/describeEdgeConfiguration",
                serde_json::json!({ "StreamName": &name }),
            )
            .await;
            assert_eq!(
                answer.body.get("SyncStatus").and_then(serde_json::Value::as_str),
                Some("DELETING"),
                "case {:?}: expected the stored configuration in the non-terminal DELETING \
                 sync status, got {:?}",
                row.case,
                answer.body
            );
        }

        let mut request = serde_json::json!({ "EdgeConfig": &submitted });
        if let Some(target) = request.as_object_mut() {
            let (member, value) = if row.by_arn {
                ("StreamARN", arn.as_str())
            } else {
                ("StreamName", name.as_str())
            };
            target.insert(
                member.to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        let answer = call(&router, "/startEdgeConfigurationUpdate", request).await;
        // The stream's own status is what the refusal is about: the non-active sentence,
        // and not the sentence the sync-status interlock carries, which names the stream
        // and the status its configuration is in.
        assert_refused_as_in_use(&answer, row.case, row.status);

        // The refusal wrote nothing: a seeded stream still carries exactly the
        // configuration it carried, in the sync status it was in, and a stream that
        // carried none still carries none once it settles.
        if row.seeded {
            let answer = call(
                &router,
                "/describeEdgeConfiguration",
                serde_json::json!({ "StreamName": &name }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {:?}: the read of the refused stream: got {} {:?}",
                row.case, answer.status, answer.body
            );
            assert_eq!(
                answer.member("EdgeConfig"),
                Some(&stored),
                "case {:?}: expected the stored EdgeConfig to stay {stored:?}, got {:?}",
                row.case,
                answer.body
            );
            let expected_sync = if row.edge_deleting { "DELETING" } else { "IN_SYNC" };
            assert_eq!(
                answer.body.get("SyncStatus").and_then(serde_json::Value::as_str),
                Some(expected_sync),
                "case {:?}: expected SyncStatus {expected_sync:?}, got {:?}",
                row.case,
                answer.body
            );
        } else {
            poll_until_active(&router, &name).await;
            let answer = call(
                &router,
                "/describeEdgeConfiguration",
                serde_json::json!({ "StreamName": &name }),
            )
            .await;
            assert_edge_configuration_not_found(&answer, row.case, "/describeEdgeConfiguration");
        }

        // The stream the delete marked really does leave the store, which is why a
        // configuration accepted in that window would have been reported stored and then
        // lost: the refusal is what keeps the caller from reading a success back as a 404.
        if row.status == "DELETING" {
            poll_until_removed(&router, &name).await;
            let answer = call(
                &router,
                "/describeEdgeConfiguration",
                serde_json::json!({ "StreamName": &name }),
            )
            .await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (404, "ResourceNotFoundException"),
                "case {:?}: expected the removed stream's read to be the missing-resource \
                 refusal, got {} {:?}",
                row.case,
                answer.status,
                answer.body
            );
        }
    }
}

/// Move the retention of the stream `name` by `change` hours in the direction `operation`
/// names, quoting the version the record carries right now as its `CurrentVersion`, and
/// assert the move was served — the retention the gate below reads is the one this write
/// leaves behind.
async fn move_retention(
    router: &MultiServiceRouter,
    name: &str,
    operation: &str,
    change: i64,
) {
    let current_version = stream_version(router, name).await;
    let answer = call(
        router,
        "/updateDataRetention",
        serde_json::json!({
            "StreamName": name,
            "CurrentVersion": current_version,
            "Operation": operation,
            "DataRetentionChangeInHours": change,
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {operation:?} by {change}: UpdateDataRetention failed with {} {:?}",
        answer.status, answer.body
    );
}

/// The `DataRetentionInHours` `DescribeStream` reports for `name`: the stored retention a
/// retention-gated write is decided against.
async fn stored_retention(router: &MultiServiceRouter, name: &str) -> i64 {
    let answer = call(
        router,
        "/describeStream",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    answer
        .body
        .get("StreamInfo")
        .and_then(|info| info.get("DataRetentionInHours"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_else(|| {
            panic!(
                "stream {name:?}: StreamInfo carries a DataRetentionInHours: {:?}",
                answer.body
            )
        })
}

/// The `ARN`s `DescribeMappedResourceConfiguration` reports for the stream `name`.
async fn mapped_resource_arns(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let answer = call(
        router,
        "/describeMappedResourceConfiguration",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    answer
        .body
        .get("MappedResourceConfigurationList")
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

/// Assert `answer` is this service's `NoDataRetentionException`: HTTP 400, the modeled
/// code, the one sentence the class carries, and the `restJson1` error envelope a client
/// reads the code off.
fn assert_refused_for_zero_retention(answer: &Answer, case: &str) {
    /// What this service answers with when the stream a configuration write names retains
    /// nothing, from [`kvs::state::ZERO_DATA_RETENTION_MESSAGE`].
    const ZERO_RETENTION: &str = "The stream data retention is set to 0 hours.";

    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        "NoDataRetentionException",
        "case {case:?}: expected NoDataRetentionException, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        ZERO_RETENTION,
        "case {case:?}: expected Message {ZERO_RETENTION:?}, got {:?}",
        answer.body
    );
    assert_eq!(
        (answer.content_type.as_str(), answer.error_type.as_str()),
        (JSON_CONTENT_TYPE, "NoDataRetentionException"),
        "case {case:?}: expected the restJson1 error envelope, got {:?}",
        answer.body
    );
}

/// RULE: a configuration write over a stream's PERSISTED media — each of the operations
/// whose model declares `NoDataRetentionException` — is decided against the retention the
/// addressed stream carries AT THE TIME OF THE CALL, so the very request that was served
/// while the stream retained data is refused with that error (HTTP 400) once
/// `UpdateDataRetention` has taken the stream's retention down to zero, the configuration
/// already stored is left exactly as it was, and taking the retention back up serves the
/// same request again.
///
/// This is the other way a stream comes to retain nothing: the companion case
/// [`a_configuration_write_over_persisted_media_needs_the_stream_to_retain_data`] drives
/// the two CREATE-time forms (zero sent, the member left out), where the stream never had
/// a configuration to lose. The rows replayed here are [`retention_gated_writes`], so the
/// refusal is pinned for every operation of this service that declares the error, across
/// both stream identifiers and across the storing and the clearing form of a write — the
/// clearing form included, because the condition is the stream's retention and not what
/// the request carries.
#[tokio::test]
async fn a_retention_gated_write_follows_the_retention_the_stream_carries_now() {
    let router = harness();

    let name = "retention-revoked";
    let stream_arn = create_stream(
        &router,
        name,
        serde_json::json!({ "DataRetentionInHours": 2 }),
    )
    .await;
    let channel_name = format!("{name}-channel");
    let channel_arn = create_channel(&router, &channel_name).await;
    poll_until_active(&router, name).await;
    poll_until_channel_active(&router, &channel_name).await;

    // Every configuration the gated operations write, stored while the stream retains
    // data: these are the writes the refusals below have to leave untouched. Each value
    // satisfies its member's modeled constraint, so the boundary validator passes the
    // request through.
    let seeded_notification = serde_json::json!({
        "Status": "ENABLED",
        "DestinationConfig": { "Uri": "arn:aws:sns:us-east-1:000000000000:kvs-revoked" }
    });
    let seeded_image = serde_json::json!({
        "Status": "ENABLED",
        "ImageSelectorType": "PRODUCER_TIMESTAMP",
        "DestinationConfig": {
            "Uri": "s3://kvs-images/revoked",
            "DestinationRegion": "us-east-1"
        },
        "SamplingInterval": 5000,
        "Format": "PNG"
    });
    let seeded_edge = serde_json::json!({
        "HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/revoked-hub",
        "RecorderConfig": {
            "MediaSourceConfig": {
                "MediaUriSecretArn": "arn:aws:secretsmanager:us-east-1:000000000000:secret:revoked",
                "MediaUriType": "RTSP_URI"
            }
        }
    });
    let seeds: Vec<(&str, &str, serde_json::Value)> = vec![
        (
            "the notification configuration",
            "/updateNotificationConfiguration",
            serde_json::json!({
                "StreamName": name,
                "NotificationConfiguration": seeded_notification.clone()
            }),
        ),
        (
            "the image generation configuration",
            "/updateImageGenerationConfiguration",
            serde_json::json!({
                "StreamName": name,
                "ImageGenerationConfiguration": seeded_image.clone()
            }),
        ),
        (
            "the edge configuration",
            "/startEdgeConfigurationUpdate",
            serde_json::json!({ "StreamName": name, "EdgeConfig": seeded_edge.clone() }),
        ),
        (
            "the channel's media storage",
            "/updateMediaStorageConfiguration",
            serde_json::json!({
                "ChannelARN": channel_arn.clone(),
                "MediaStorageConfiguration": { "Status": "ENABLED", "StreamARN": stream_arn.clone() }
            }),
        ),
    ];
    for (what, path, request) in &seeds {
        let answer = call(&router, path, request.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case \"seeding {what}\": expected HTTP 200, got {} {:?}",
            answer.status, answer.body
        );
    }
    // A FURTHER edge submission needs the terminal sync status, so the replays below are
    // not refused for that reason instead of the one under test.
    poll_until_edge_synced(&router, name).await;

    // The retention the gate reads is the stream's own, and it is this write that moves
    // it: the record goes from two hours to none without the configurations it carries
    // being touched.
    move_retention(&router, name, "DECREASE_DATA_RETENTION", 2).await;
    assert_eq!(
        stored_retention(&router, name).await,
        0,
        "case \"the retention taken down to zero\": the stream still reports retention"
    );

    for write in retention_gated_writes() {
        let case = format!("the retention taken down to zero: {}", write.case);
        let answer = call(
            &router,
            write.path,
            (write.request)(name, &stream_arn, &channel_arn),
        )
        .await;
        assert_refused_for_zero_retention(&answer, &case);
    }

    // Nothing a refused write carried reached the store, and nothing it would have
    // CLEARED was cleared either: every configuration seeded above reads back exactly as
    // it was stored.
    let answer = call(
        &router,
        "/describeNotificationConfiguration",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        answer.member("NotificationConfiguration"),
        Some(&seeded_notification),
        "case \"the refusals leave the stored notification configuration\": got {} {:?}",
        answer.status,
        answer.body
    );
    let answer = call(
        &router,
        "/describeImageGenerationConfiguration",
        serde_json::json!({ "StreamARN": stream_arn.clone() }),
    )
    .await;
    assert_eq!(
        answer.member("ImageGenerationConfiguration"),
        Some(&seeded_image),
        "case \"the refusals leave the stored image generation configuration\": got {} {:?}",
        answer.status,
        answer.body
    );
    let answer = call(
        &router,
        "/describeEdgeConfiguration",
        serde_json::json!({ "StreamName": name }),
    )
    .await;
    assert_eq!(
        answer.member("EdgeConfig"),
        Some(&seeded_edge),
        "case \"the refusals leave the stored edge configuration\": got {} {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        mapped_resource_arns(&router, name).await,
        vec![channel_arn.clone()],
        "case \"the refusals leave the channel mapped to the stream\""
    );

    // And the gate follows the retention back up: the same requests, against the same
    // stream, are served once the record retains data again.
    move_retention(&router, name, "INCREASE_DATA_RETENTION", 1).await;
    assert_eq!(
        stored_retention(&router, name).await,
        1,
        "case \"the retention taken back up\": the stream reports the wrong retention"
    );

    for write in retention_gated_writes() {
        let case = format!("the retention taken back up: {}", write.case);
        let answer = call(
            &router,
            write.path,
            (write.request)(name, &stream_arn, &channel_arn),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?}",
            answer.status, answer.body
        );
        if write.path == "/startEdgeConfigurationUpdate" {
            poll_until_edge_synced(&router, name).await;
        }
    }

    // The served rows really wrote: the last row for each of the two configurations is
    // the CLEARING form, so both read back absent, and the mapping the media-storage row
    // re-stated is still the one pair.
    for (read_path, member) in [
        ("/describeNotificationConfiguration", "NotificationConfiguration"),
        ("/describeImageGenerationConfiguration", "ImageGenerationConfiguration"),
    ] {
        let answer = call(
            &router,
            read_path,
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        assert!(
            answer.status == 200 && answer.reports_null(member),
            "case \"the clearing write once the stream retains data again\": expected \
             {member} absent, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    assert_eq!(
        mapped_resource_arns(&router, name).await,
        vec![channel_arn],
        "case \"the media storage write once the stream retains data again\""
    );
}
