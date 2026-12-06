// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage for the WebRTC signaling-channel slice of Kinesis Video
//! Streams: `CreateSignalingChannel`, `DescribeSignalingChannel`,
//! `ListSignalingChannels`, `GetSignalingChannelEndpoint`,
//! `DescribeMediaStorageConfiguration`, `ListTagsForResource` and
//! `DeleteSignalingChannel`.
//!
//! Every case drives the real request walk (route -> deserialize -> validate ->
//! handle -> serialize) through [`MultiServiceRouter::dispatch`], so a response here
//! is the same bytes a client on the socket would see — including the `restJson1`
//! error envelope (`Content-Type: application/json` plus `x-amzn-errortype`) every
//! failure has to carry.
//!
//! Where a modeled `@pattern` has to be proved, the test feeds the generated value
//! BACK IN through an input member carrying that same pattern (`ChannelARN`,
//! `CurrentVersion`, `NextToken`). The boundary validator is then the oracle for the
//! pattern, instead of this file re-implementing one.
//!
//! The suites at the end of this file assert the SENTENCES this surface refuses with:
//! the version-conflict sentence of the two channel mutations guarded by
//! `CurrentVersion`, the not-found sentence of the three operations keyed on a bare
//! `ResourceARN` (which name whichever resource kind that ARN's resource segment names,
//! so a stream ARN is covered here too), the duplicate-name sentence of the two creates,
//! the sentence a `WEBRTC` endpoint request on a channel with no media-storage
//! configuration carries, and the sentence an endpoint request missing the configuration,
//! its protocols or its role carries.
//!
//! The suites after those assert the page bound an UNBOUNDED listing applies: the default
//! documented on the operation's own `MaxResults` member, read here on the channel listing
//! and on the sibling stream listing that shares the member's range shape while
//! documenting a different default.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

/// A router carrying only this service, over its own engine, with request
/// authentication off so a case can send an unsigned-but-scoped request.
///
/// It is SERVED at [`SERVED_BASE`] (`MultiServiceRouter::set_url_base`, which is what
/// `OperationContext::endpoint` reports), because an address this service announces for a
/// client to dial is the address this process answers on — so a case that reads an
/// announced endpoint has a served address to compare it with.
fn harness() -> MultiServiceRouter {
    harness_with_engine().1
}

/// [`harness`] together with the engine it is built on, for a case that has to put a
/// stored record into a status directly: the statuses this surface refuses for are
/// transient by design, so a case that waited for one to arrive would be racing the span
/// the clock owes instead of stating the rule.
fn harness_with_engine() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(
        EndpointUrl::parse(SERVED_BASE).unwrap_or_else(|| panic!("{SERVED_BASE} must parse")),
    );
    router.register_service(kvs::EmulatedService::new(Arc::clone(&engine)));
    (engine, router)
}

/// The emulator endpoint every case addresses: one of AWS's own regional hosts, which is
/// what a client that resolves them sends — and which this process does not answer on, so
/// it is NOT an address this service may announce back.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The base URL this process is SERVED at: the address every endpoint this service
/// announces for a client to dial has to name.
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// That base's `host:port`, which is the authority an announced endpoint carries under the
/// scheme its `ChannelProtocol` names.
const SERVED_AUTHORITY: &str = "127.0.0.1:9297";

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

    /// The text of a failure, from the `Message` member every error shape of this model
    /// declares. Each suite module of this target owns its own view of an answer (this
    /// one carries the envelope headers the sibling suites do not assert), so this is
    /// that accessor for THIS module's `Answer` rather than a second copy of a shared
    /// helper.
    fn message(&self) -> String {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// POST one restJson1 call to `path`.
async fn call(router: &MultiServiceRouter, path: &str, body: serde_json::Value) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{ENDPOINT_HOST}{path}"))
        .header("host", ENDPOINT_HOST)
        .header("content-type", "application/json")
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

/// Create `name` with `extra` merged into the request, and return its `ChannelARN`.
async fn create_channel_with(
    router: &MultiServiceRouter,
    name: &str,
    extra: serde_json::Value,
) -> String {
    let mut request = serde_json::json!({ "ChannelName": name });
    if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let answer = call(router, "/createSignalingChannel", request).await;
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

/// Create `name` with nothing but its name, and return its `ChannelARN`.
async fn create_channel(router: &MultiServiceRouter, name: &str) -> String {
    create_channel_with(router, name, serde_json::json!({})).await
}

/// Describe `name` and return its `ChannelInfo`.
async fn describe_channel(router: &MultiServiceRouter, name: &str) -> serde_json::Value {
    let answer = call(
        router,
        "/describeSignalingChannel",
        serde_json::json!({ "ChannelName": name }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {name:?}: DescribeSignalingChannel failed with {:?}",
        answer.body
    );
    answer
        .body
        .get("ChannelInfo")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {name:?}: DescribeSignalingChannel returned no ChannelInfo: {:?}",
                answer.body
            )
        })
}

/// Wait out [`kvs::state::CHANNEL_ACTIVATION_SPAN`] so the clock owes every freshly
/// created channel its move to `ACTIVE`.
fn wait_for_activation() {
    std::thread::sleep(kvs::state::CHANNEL_ACTIVATION_SPAN + Duration::from_millis(150));
}

/// How many times a case looks for a channel to reach `ACTIVE` before failing, at
/// [`ACTIVE_POLL_INTERVAL`] apart: a budget far above the span the control plane owes the
/// transition, and bounded so a case whose channel never activates fails instead of
/// hanging.
const ACTIVE_POLL_ATTEMPTS: usize = 1_200;

/// How long a case waits between looks; see [`ACTIVE_POLL_ATTEMPTS`].
const ACTIVE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Poll `DescribeSignalingChannel` until `name` reports `ACTIVE`, as a client waiting on
/// the asynchronous create or update does, and answer the `Version` it carries then.
/// Waits for the CONDITION, never for a fixed time.
///
/// Each suite module of this target owns its own view of an answer and its own `call`
/// (see this file's header), so this is that poll for THIS module's helpers rather than a
/// second copy of a shared one.
async fn wait_until_active(router: &MultiServiceRouter, name: &str) -> String {
    for _ in 0..ACTIVE_POLL_ATTEMPTS {
        let info = describe_channel(router, name).await;
        if info["ChannelStatus"] == "ACTIVE" {
            return info["Version"]
                .as_str()
                .unwrap_or_else(|| panic!("case {name:?}: ChannelInfo carries a Version"))
                .to_string();
        }
        tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
    panic!("case {name:?}: the channel must reach ACTIVE within {ACTIVE_POLL_ATTEMPTS} looks");
}

/// Poll `DescribeStream` until `name` reports `ACTIVE`, the status a write of a stored
/// STREAM is served in; the companion of [`wait_until_active`] for the other resource
/// kind this file's later suites address, over this module's own `call`.
async fn wait_until_stream_active(router: &MultiServiceRouter, name: &str) {
    for _ in 0..ACTIVE_POLL_ATTEMPTS {
        let answer = call(
            router,
            "/describeStream",
            serde_json::json!({ "StreamName": name }),
        )
        .await;
        if answer.body["StreamInfo"]["Status"] == "ACTIVE" {
            return;
        }
        tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
    panic!("case {name:?}: the stream must reach ACTIVE within {ACTIVE_POLL_ATTEMPTS} looks");
}

/// Poll `DescribeSignalingChannel` until the store no longer holds `name`, i.e. until the
/// read is the missing-resource refusal, as a client watching the asynchronous delete
/// finish does. The removal's own span is not what a case asserts, only that the removal
/// falls due at all, so this waits for the CONDITION under the same bounded budget
/// [`wait_until_active`] uses.
async fn wait_until_channel_gone(router: &MultiServiceRouter, name: &str) {
    for _ in 0..ACTIVE_POLL_ATTEMPTS {
        let answer = call(
            router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        if (answer.status, answer.error_code().as_str()) == (404, "ResourceNotFoundException") {
            return;
        }
        tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
    panic!(
        "case {name:?}: the deleted channel must be removed within {ACTIVE_POLL_ATTEMPTS} looks"
    );
}

/// RULE: a created signaling channel is persisted, and every reader reports the record
/// that was stored — the whole client script of the issue over one store: create, read
/// back, list, resolve endpoints, read the media-storage configuration and the tags,
/// delete, and read back the absence.
#[tokio::test]
async fn a_signaling_channel_is_created_read_listed_endpointed_and_deleted() {
    let router = harness();

    let answer = call(
        &router,
        "/createSignalingChannel",
        serde_json::json!({
            "ChannelName": "demo-channel",
            "ChannelType": "SINGLE_MASTER",
            "SingleMasterConfiguration": { "MessageTtlSeconds": 60 },
            "Tags": [{ "Key": "stage", "Value": "test" }]
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "CreateSignalingChannel: got {:?}",
        answer.body
    );
    assert_eq!(
        answer.content_type, "application/json",
        "CreateSignalingChannel must answer in the restJson1 envelope, got {:?}",
        answer.content_type
    );
    let arn = answer
        .body
        .get("ChannelARN")
        .and_then(serde_json::Value::as_str)
        .expect("CreateSignalingChannel returns a ChannelARN")
        .to_string();

    // A freshly created channel is reported in the non-terminal status the asynchronous
    // create leaves it in, and the clock owes it ACTIVE.
    let info = describe_channel(&router, "demo-channel").await;
    assert_eq!(
        info["ChannelStatus"], "CREATING",
        "a channel read immediately after its create must still be CREATING: {info:?}"
    );
    wait_for_activation();
    let info = describe_channel(&router, "demo-channel").await;
    assert_eq!(
        info["ChannelStatus"], "ACTIVE",
        "a channel read after the activation span must be ACTIVE: {info:?}"
    );
    assert_eq!(
        info["ChannelARN"], arn,
        "DescribeSignalingChannel must report the ARN the create minted: {info:?}"
    );
    assert_eq!(
        info["ChannelName"], "demo-channel",
        "DescribeSignalingChannel must report the stored name: {info:?}"
    );
    assert_eq!(
        info["ChannelType"], "SINGLE_MASTER",
        "DescribeSignalingChannel must report the stored type: {info:?}"
    );
    assert_eq!(
        info["SingleMasterConfiguration"]["MessageTtlSeconds"], 60,
        "DescribeSignalingChannel must report the stored TTL: {info:?}"
    );
    let version = info["Version"]
        .as_str()
        .expect("ChannelInfo carries a Version")
        .to_string();

    // The listing reports the same record the reader does.
    let answer = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
    assert_eq!(
        answer.status, 200,
        "ListSignalingChannels: got {:?}",
        answer.body
    );
    let listed = answer.body["ChannelInfoList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        listed.len(),
        1,
        "ListSignalingChannels must report the one stored channel, got {listed:?}"
    );
    assert_eq!(
        listed[0], info,
        "the listed entry must be the described record, got {:?} for {info:?}",
        listed[0]
    );

    // The tags the create carried read back through the tag reader.
    let answer = call(
        &router,
        "/ListTagsForResource",
        serde_json::json!({ "ResourceARN": arn.clone() }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "ListTagsForResource: got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["Tags"],
        serde_json::json!({ "stage": "test" }),
        "ListTagsForResource must report the tags the create carried, got {:?}",
        answer.body
    );

    // A channel created without a media-storage configuration has none.
    let answer = call(
        &router,
        "/describeMediaStorageConfiguration",
        serde_json::json!({ "ChannelARN": arn.clone() }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "DescribeMediaStorageConfiguration: got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["MediaStorageConfiguration"]["Status"], "DISABLED",
        "a channel with no media storage reports DISABLED, got {:?}",
        answer.body
    );
    assert!(
        answer.body["MediaStorageConfiguration"]
            .get("StreamARN")
            .is_none_or(serde_json::Value::is_null),
        "a disabled media-storage configuration names no stream, got {:?}",
        answer.body
    );

    // The delete is asynchronous, so the accepted call leaves the record in the
    // non-terminal status and the clock owes its removal; once it falls due every reader
    // states its absence.
    let answer = call(
        &router,
        "/deleteSignalingChannel",
        serde_json::json!({ "ChannelARN": arn.clone(), "CurrentVersion": version }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "DeleteSignalingChannel: got {:?}",
        answer.body
    );

    let info = describe_channel(&router, "demo-channel").await;
    assert_eq!(
        info["ChannelStatus"], "DELETING",
        "a channel read immediately after its delete must still report DELETING: {info:?}"
    );

    wait_until_channel_gone(&router, "demo-channel").await;

    let answer = call(
        &router,
        "/describeSignalingChannel",
        serde_json::json!({ "ChannelName": "demo-channel" }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "DescribeSignalingChannel after the removal falls due: got {} {:?}",
        answer.status,
        answer.body
    );

    let answer = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
    assert_eq!(
        answer.body["ChannelInfoList"],
        serde_json::json!([]),
        "ListSignalingChannels after delete must be empty, got {:?}",
        answer.body
    );
}

/// RULE: a reader addressed by `ChannelName` and the same reader addressed by the
/// `ChannelARN` the create minted resolve to the ONE stored record; the choice between the
/// two identifiers is EXCLUSIVE, so a pair naming neither or both — even two that agree —
/// is a bad argument (400), and an identifier that names no stored record is a missing
/// resource (404), stated the same way by every reader that takes the pair.
#[tokio::test]
async fn every_channel_reader_resolves_the_same_record_from_either_identifier() {
    let router = harness();
    let arn = create_channel(&router, "present").await;
    let other_arn = create_channel(&router, "other").await;
    wait_for_activation();

    // The two readers that take a ChannelName/ChannelARN pair, and the member each one
    // answers with.
    let readers = [
        ("/describeSignalingChannel", "ChannelInfo"),
        (
            "/describeMediaStorageConfiguration",
            "MediaStorageConfiguration",
        ),
    ];

    for (path, member) in readers {
        // Rows differ along which identifier is supplied, how many, and whether they
        // agree — the dimensions the resolution rule generalises over.
        let rows: Vec<(&str, serde_json::Value, u16, &str)> = vec![
            (
                "the name alone",
                serde_json::json!({ "ChannelName": "present" }),
                200,
                "",
            ),
            (
                "the ARN alone",
                serde_json::json!({ "ChannelARN": arn.clone() }),
                200,
                "",
            ),
            (
                "the name and the ARN, agreeing",
                serde_json::json!({ "ChannelName": "present", "ChannelARN": arn.clone() }),
                400,
                "InvalidArgumentException",
            ),
            (
                "neither identifier",
                serde_json::json!({}),
                400,
                "InvalidArgumentException",
            ),
            (
                "the name and the ARN, naming different channels",
                serde_json::json!({ "ChannelName": "present", "ChannelARN": other_arn.clone() }),
                400,
                "InvalidArgumentException",
            ),
            (
                "a name that is not in the store",
                serde_json::json!({ "ChannelName": "no-such-channel" }),
                404,
                "ResourceNotFoundException",
            ),
            (
                "an ARN that is not in the store",
                serde_json::json!({
                    "ChannelARN": "arn:aws:kinesisvideo:us-east-1:000000000000:channel/ghost/1"
                }),
                404,
                "ResourceNotFoundException",
            ),
            (
                "a stream's ARN, which names no channel",
                serde_json::json!({
                    "ChannelARN": "arn:aws:kinesisvideo:us-east-1:000000000000:stream/present/1"
                }),
                404,
                "ResourceNotFoundException",
            ),
        ];

        for (case, body, expected_status, expected_code) in rows {
            let answer = call(&router, path, body.clone()).await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (expected_status, expected_code),
                "case {case:?} on {path}: expected HTTP {expected_status} {expected_code:?}, \
                 got {} {:?} ({:?})",
                answer.status,
                answer.error_code(),
                answer.body
            );
            if expected_status == 200 {
                assert!(
                    answer.body.get(member).is_some(),
                    "case {case:?} on {path}: a success must carry {member}, got {:?}",
                    answer.body
                );
            }
        }
    }
}

/// RULE: every failure of this service is rendered in the `restJson1` error envelope —
/// `Content-Type: application/json`, an `x-amzn-errortype` naming a MODELED error, and
/// that error's modeled HTTP status.
#[tokio::test]
async fn every_signaling_channel_failure_is_a_modeled_restjson1_error() {
    let router = harness();
    let arn = create_channel(&router, "envelope").await;
    wait_for_activation();

    // The errors the channel surface declares, one row each: the status comes from the
    // shape's `@httpError` (`smithy_query(query="operation", …)` on each operation).
    let rows: Vec<(&str, &str, serde_json::Value, u16, &str)> = vec![
        (
            "a create under a name already in the store",
            "/createSignalingChannel",
            serde_json::json!({ "ChannelName": "envelope" }),
            400,
            "ResourceInUseException",
        ),
        (
            "a create with a name outside the modeled ChannelName pattern",
            "/createSignalingChannel",
            serde_json::json!({ "ChannelName": "not a valid name!" }),
            400,
            "InvalidArgumentException",
        ),
        (
            "a describe of a channel that is not in the store",
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": "absent" }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an endpoint request for a channel that is not in the store",
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1",
                "SingleMasterChannelEndpointConfiguration": {
                    "Protocols": ["WSS"], "Role": "MASTER"
                }
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a tag listing for a resource that is not in the store",
            "/ListTagsForResource",
            serde_json::json!({
                "ResourceARN": "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1"
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a media-storage read for a channel that is not in the store",
            "/describeMediaStorageConfiguration",
            serde_json::json!({ "ChannelName": "absent" }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a delete of a channel that is not in the store",
            "/deleteSignalingChannel",
            serde_json::json!({
                "ChannelARN": "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1"
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "a delete whose CurrentVersion is not the stored one",
            "/deleteSignalingChannel",
            serde_json::json!({ "ChannelARN": arn.clone(), "CurrentVersion": "stale1" }),
            400,
            "VersionMismatchException",
        ),
        (
            "a listing resumed from a token this service never minted",
            "/listSignalingChannels",
            serde_json::json!({ "NextToken": "bm90LWEtdG9rZW4=" }),
            400,
            "InvalidArgumentException",
        ),
        (
            "a WEBRTC endpoint on a channel not configured for ingestion",
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": {
                    "Protocols": ["WEBRTC"], "Role": "MASTER"
                }
            }),
            400,
            "InvalidArgumentException",
        ),
        (
            "an endpoint request naming no endpoint configuration",
            "/getSignalingChannelEndpoint",
            serde_json::json!({ "ChannelARN": arn.clone() }),
            400,
            "InvalidArgumentException",
        ),
        (
            "an endpoint request naming protocols but no role",
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": { "Protocols": ["WSS"] }
            }),
            400,
            "InvalidArgumentException",
        ),
        (
            "an endpoint request naming a role but no protocols",
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": { "Role": "MASTER" }
            }),
            400,
            "InvalidArgumentException",
        ),
    ];

    for (case, path, body, expected_status, expected_code) in rows {
        let answer = call(&router, path, body).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected HTTP {expected_status} {expected_code:?}, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.content_type, "application/json",
            "case {case:?}: a restJson1 error carries Content-Type application/json, got {:?}",
            answer.content_type
        );
        assert_eq!(
            answer.error_type, expected_code,
            "case {case:?}: a restJson1 error names its shape in x-amzn-errortype, got {:?}",
            answer.error_type
        );
    }

    // The refused create stored nothing.
    let answer = call(
        &router,
        "/describeSignalingChannel",
        serde_json::json!({ "ChannelName": "not" }),
    )
    .await;
    assert_eq!(
        answer.status, 404,
        "a refused create must store no record, got {} with {:?}",
        answer.status, answer.body
    );
}

/// RULE: a create that names no `ChannelType` or `SingleMasterConfiguration` stores the
/// values AWS documents as the defaults (`SINGLE_MASTER`, a 60-second message TTL), and
/// one that names them stores what it was sent — as long as the service serves the value,
/// which for `ChannelType` is `SINGLE_MASTER` alone (see
/// [`a_create_serves_only_the_channel_type_the_member_doc_supports`]).
///
/// `MessageTtlSeconds` rows walk its modeled `range` (5..120, from
/// `smithy_query(query="shape", shape="MessageTtlSeconds")`): each published bound, a
/// value between them, and one past each bound, which the boundary refuses as this
/// service's `InvalidArgumentException`.
#[tokio::test]
async fn a_create_stores_the_documented_defaults_and_every_value_it_is_sent() {
    let router = harness();

    // (case, name, request extras, expected status, expected ChannelType, expected TTL)
    let rows: Vec<(&str, &str, serde_json::Value, u16, &str, i64)> = vec![
        (
            "neither type nor configuration named",
            "defaults",
            serde_json::json!({}),
            200,
            "SINGLE_MASTER",
            60,
        ),
        (
            "an empty SingleMasterConfiguration",
            "empty-config",
            serde_json::json!({ "SingleMasterConfiguration": {} }),
            200,
            "SINGLE_MASTER",
            60,
        ),
        (
            "the type named explicitly",
            "typed",
            serde_json::json!({ "ChannelType": "SINGLE_MASTER" }),
            200,
            "SINGLE_MASTER",
            60,
        ),
        (
            "the other modeled ChannelType, which the member doc says is unsupported",
            "full-mesh",
            serde_json::json!({ "ChannelType": "FULL_MESH" }),
            400,
            "",
            0,
        ),
        (
            "the published minimum TTL",
            "ttl-min",
            serde_json::json!({ "SingleMasterConfiguration": { "MessageTtlSeconds": 5 } }),
            200,
            "SINGLE_MASTER",
            5,
        ),
        (
            "a TTL between the bounds",
            "ttl-mid",
            serde_json::json!({ "SingleMasterConfiguration": { "MessageTtlSeconds": 37 } }),
            200,
            "SINGLE_MASTER",
            37,
        ),
        (
            "the published maximum TTL",
            "ttl-max",
            serde_json::json!({ "SingleMasterConfiguration": { "MessageTtlSeconds": 120 } }),
            200,
            "SINGLE_MASTER",
            120,
        ),
        (
            "one below the published minimum TTL",
            "ttl-under",
            serde_json::json!({ "SingleMasterConfiguration": { "MessageTtlSeconds": 4 } }),
            400,
            "",
            0,
        ),
        (
            "one above the published maximum TTL",
            "ttl-over",
            serde_json::json!({ "SingleMasterConfiguration": { "MessageTtlSeconds": 121 } }),
            400,
            "",
            0,
        ),
        (
            "a ChannelType outside the modeled enum",
            "bad-type",
            serde_json::json!({ "ChannelType": "MULTI_MASTER" }),
            400,
            "",
            0,
        ),
    ];

    for (case, name, extra, expected_status, expected_type, expected_ttl) in rows {
        let mut request = serde_json::json!({ "ChannelName": name });
        if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
            for (key, value) in source {
                target.insert(key.clone(), value.clone());
            }
        }
        let answer = call(&router, "/createSignalingChannel", request).await;
        assert_eq!(
            answer.status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} with {:?}",
            answer.status, answer.body
        );
        if expected_status != 200 {
            assert_eq!(
                answer.error_code(),
                "InvalidArgumentException",
                "case {case:?}: a value outside a modeled constraint is this service's \
                 InvalidArgumentException, got {:?}",
                answer.body
            );
            continue;
        }
        let info = describe_channel(&router, name).await;
        assert_eq!(
            info["ChannelType"], expected_type,
            "case {case:?}: expected ChannelType {expected_type:?}, got {info:?}"
        );
        assert_eq!(
            info["SingleMasterConfiguration"]["MessageTtlSeconds"], expected_ttl,
            "case {case:?}: expected MessageTtlSeconds {expected_ttl}, got {info:?}"
        );
    }
}

/// RULE: where a member's own documentation names which of a modeled enum's values the
/// service supports, a request naming one it does not is refused with the modeled
/// `InvalidArgumentException` (HTTP 400) and persists nothing — so no read, and no later
/// refusal quoting the stored record, ever reports a value the service does not serve.
///
/// For `CreateSignalingChannelInput$ChannelType` that documentation is "Currently,
/// `SINGLE_MASTER` is the only supported channel type"
/// (`smithy_query(query="doc", shape="CreateSignalingChannelInput", member="ChannelType")`),
/// so the supported set is `kvs::state::SUPPORTED_CHANNEL_TYPES` and every other value of
/// the modeled enum is refused. The rows are built FROM that enum
/// (`kvs::ops::types::CHANNEL_TYPE_VALUES`, from `smithy_query(query="shape",
/// shape="ChannelType")`), so a value the model gains is covered here rather than silently
/// accepted, plus the two cases no enum value covers: a request naming no type at all,
/// which takes the documented default, and one naming a string the enum does not hold,
/// which the boundary refuses in the same code.
#[tokio::test]
async fn a_create_serves_only_the_channel_type_the_member_doc_supports() {
    /// The sentence this service refuses a `ChannelType` it does not serve with: the
    /// modeled shape's own wording with the member named, then the rule the member's
    /// documentation states.
    const UNSUPPORTED_SENTENCE: &str = "The value for ChannelType is invalid. Currently, \
                                        SINGLE_MASTER is the only supported channel type.";

    let router = harness();

    let modeled: BTreeSet<&str> = kvs::ops::types::CHANNEL_TYPE_VALUES
        .iter()
        .copied()
        .collect();
    let supported: BTreeSet<&str> = kvs::state::SUPPORTED_CHANNEL_TYPES
        .iter()
        .copied()
        .collect();
    assert!(
        !supported.is_empty() && supported.is_subset(&modeled),
        "the supported channel types must be a non-empty subset of the modeled enum, got \
         {supported:?} for {modeled:?}"
    );
    // The type a create the service DOES serve names, used to show a refused create left
    // the channel name free.
    let served_type = kvs::state::SUPPORTED_CHANNEL_TYPES
        .first()
        .copied()
        .expect("the service serves at least one channel type");

    // (case, the ChannelType the request names, whether the service serves it)
    let mut rows: Vec<(String, Option<String>, bool)> = modeled
        .iter()
        .map(|value| {
            (
                format!("the modeled ChannelType {value}"),
                Some((*value).to_string()),
                supported.contains(value),
            )
        })
        .collect();
    rows.push(("no ChannelType at all".to_string(), None, true));
    rows.push((
        "a ChannelType outside the modeled enum".to_string(),
        Some("MULTI_MASTER".to_string()),
        false,
    ));
    rows.push((
        "a supported ChannelType in the wrong case".to_string(),
        Some("single_master".to_string()),
        false,
    ));

    for (index, (case, requested, served)) in rows.iter().enumerate() {
        let name = format!("channel-type-{index}");
        let mut request = serde_json::json!({ "ChannelName": name.clone() });
        if let (Some(target), Some(value)) = (request.as_object_mut(), requested.as_deref()) {
            target.insert("ChannelType".to_string(), serde_json::json!(value));
        }
        let answer = call(&router, "/createSignalingChannel", request).await;

        if *served {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a served ChannelType must create the channel, got {} with \
                 {:?}",
                answer.status, answer.body
            );
            let expected = requested
                .clone()
                .unwrap_or_else(|| kvs::state::CHANNEL_TYPE_SINGLE_MASTER.to_string());
            let info = describe_channel(&router, &name).await;
            assert_eq!(
                info["ChannelType"],
                serde_json::json!(expected),
                "case {case:?}: expected the stored ChannelType {expected:?}, got {info:?}"
            );
            continue;
        }

        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "InvalidArgumentException"),
            "case {case:?}: expected HTTP 400 InvalidArgumentException, got {} {:?}",
            answer.status,
            answer.body
        );
        // The sentence is this service's own only for a value the modeled enum HOLDS: one
        // outside it never reaches the handler, so it carries the boundary's own constraint
        // wording instead (asserted by the boundary suite).
        if requested
            .as_deref()
            .is_some_and(|value| modeled.contains(value))
        {
            let actual = answer.message();
            assert_eq!(
                actual, UNSUPPORTED_SENTENCE,
                "case {case:?}: expected Message {UNSUPPORTED_SENTENCE:?}, got {actual:?}"
            );
        }

        // The refused create persisted nothing: no record to read, nothing in the listing,
        // and the name still free for a create the service does serve.
        let answer = call(
            &router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name.clone() }),
        )
        .await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: a refused create must store no record, got {} with {:?}",
            answer.status, answer.body
        );
        let answer = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
        let listed = answer.body["ChannelInfoList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !listed
                .iter()
                .any(|entry| entry["ChannelName"] == serde_json::json!(name.clone())),
            "case {case:?}: a refused create must appear in no listing, got {listed:?}"
        );
        let arn = create_channel_with(
            &router,
            &name,
            serde_json::json!({ "ChannelType": served_type }),
        )
        .await;
        assert!(
            arn.contains(&name),
            "case {case:?}: the refused name must still be free, got {arn:?}"
        );
        let info = describe_channel(&router, &name).await;
        assert_eq!(
            info["ChannelType"],
            serde_json::json!(served_type),
            "case {case:?}: expected the stored ChannelType {served_type:?}, got {info:?}"
        );
    }
}

/// RULE: `GetSignalingChannelEndpoint` answers with ONE endpoint per `ChannelProtocol`
/// the request asks for, in the scheme that protocol names, addressed at the emulator
/// the request arrived on — so a client can connect to what it is handed. The entries
/// are listed by `ChannelProtocol` value, which is the service's own order rather than
/// the request's, so the same set of protocols is answered the same way whichever order
/// the request names them in.
///
/// The protocol catalog is the modeled `ChannelProtocol` enum
/// (`smithy_query(query="shape", shape="ChannelProtocol")`, exposed as
/// [`kvs::ops::types::CHANNEL_PROTOCOL_VALUES`]): rows cover each of its values —
/// including `WEBRTC`, which the issue did not cite — in both roles, singly and
/// together.
#[tokio::test]
async fn an_endpoint_is_reported_for_every_protocol_the_request_names() {
    let router = harness();
    let arn = create_channel(&router, "endpoints").await;
    wait_for_activation();

    // Every modeled protocol must be covered by the scheme table below, so a protocol
    // added to the model shows up here rather than silently.
    let covered: BTreeSet<&str> = ["WSS", "HTTPS", "WEBRTC"].into_iter().collect();
    let modeled: BTreeSet<&str> = kvs::ops::types::CHANNEL_PROTOCOL_VALUES
        .iter()
        .copied()
        .collect();
    assert_eq!(
        covered, modeled,
        "the rows below must cover every modeled ChannelProtocol, got {covered:?} for {modeled:?}"
    );

    // One row of the endpoint table: the case name, the protocols the request asks for,
    // the `Role` it names (`None` for a request that names none), and the
    // protocol-and-scheme pairs the answer must carry, in order.
    type EndpointRow<'a> = (
        &'a str,
        Vec<&'a str>,
        Option<&'a str>,
        Vec<(&'a str, &'a str)>,
    );

    let rows: Vec<EndpointRow<'_>> = vec![
        (
            "a websocket endpoint for the master",
            vec!["WSS"],
            Some("MASTER"),
            vec![("WSS", "wss")],
        ),
        (
            "a websocket endpoint for a viewer",
            vec!["WSS"],
            Some("VIEWER"),
            vec![("WSS", "wss")],
        ),
        (
            "an HTTPS endpoint",
            vec!["HTTPS"],
            Some("VIEWER"),
            vec![("HTTPS", "https")],
        ),
        (
            "both signaling protocols at once",
            vec!["WSS", "HTTPS"],
            Some("MASTER"),
            vec![("HTTPS", "https"), ("WSS", "wss")],
        ),
        (
            "the same two named in the other order",
            vec!["HTTPS", "WSS"],
            Some("MASTER"),
            vec![("HTTPS", "https"), ("WSS", "wss")],
        ),
    ];

    for (case, protocols, role, expected) in rows {
        let mut configuration = serde_json::json!({ "Protocols": protocols });
        if let (Some(target), Some(role)) = (configuration.as_object_mut(), role) {
            target.insert("Role".to_string(), serde_json::json!(role));
        }
        let answer = call(
            &router,
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": configuration
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let listed = answer.body["ResourceEndpointList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            listed.len(),
            expected.len(),
            "case {case:?}: expected {} endpoints, got {listed:?}",
            expected.len()
        );
        for (index, (protocol, scheme)) in expected.iter().enumerate() {
            assert_eq!(
                listed[index]["Protocol"], *protocol,
                "case {case:?}: endpoint {index} must name {protocol}, got {:?}",
                listed[index]
            );
            let reported = listed[index]["ResourceEndpoint"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if *protocol == "WSS" {
                // "If you specify WSS as the protocol, this API produces a secure
                // websocket endpoint": a peer completes an opening handshake against it,
                // which this emulator serves on a socket of its own rather than at its
                // front door, so the announced value is the address that socket landed on
                // — loopback, because that is where the core binds a resource listener.
                let authority = reported
                    .strip_prefix("wss://")
                    .unwrap_or_else(|| panic!("case {case:?}: expected a wss:// URL, got {reported:?}"));
                let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
                    panic!("case {case:?}: expected a host:port, got {authority:?}")
                });
                assert_eq!(
                    host, "127.0.0.1",
                    "case {case:?}: the websocket endpoint must be one this emulator serves, \
                     got {reported:?}"
                );
                assert!(
                    port.parse::<u16>().is_ok_and(|port| port > 0),
                    "case {case:?}: the websocket endpoint must name the port it is served \
                     on, got {reported:?}"
                );
            } else {
                // The request addressed one of AWS's own regional hosts, which this
                // process does not answer on, so the announced endpoint names the address
                // it IS served at.
                assert_eq!(
                    reported,
                    format!("{scheme}://{SERVED_AUTHORITY}"),
                    "case {case:?}: endpoint {index} must address this emulator over \
                     {scheme}, got {:?}",
                    listed[index]
                );
            }
        }
    }

    // A request that leaves the endpoint configuration, its protocols or its role
    // unnamed names no endpoint to resolve, so it is a bad argument rather than an empty
    // success: neither the protocol nor the role can be inferred.
    for (case, body) in [
        (
            "no endpoint configuration at all",
            serde_json::json!({ "ChannelARN": arn.clone() }),
        ),
        (
            "an empty endpoint configuration",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": {}
            }),
        ),
        (
            "a role but no protocols",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": { "Role": "VIEWER" }
            }),
        ),
        (
            "protocols but no role",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": { "Protocols": ["HTTPS"] }
            }),
        ),
    ] {
        let answer = call(&router, "/getSignalingChannelEndpoint", body).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "InvalidArgumentException"),
            "case {case:?}: expected HTTP 400 InvalidArgumentException, got {} {:?}",
            answer.status,
            answer.body
        );
    }
}

/// RULE: the `Protocols` of an endpoint request name a SET of `ChannelProtocol`s — the
/// modeled `ListOfProtocols` carries no `uniqueItems`
/// (`smithy_query(query="shape", shape="ListOfProtocols")`: a list of `ChannelProtocol`
/// bounded only by `@length(min: 1, max: 5)`), so a legal request may name the same value
/// more than once — and the answer carries exactly ONE endpoint per DISTINCT protocol
/// asked for. The answer therefore depends on that set alone: neither how many times a
/// protocol is named nor in what order changes which endpoints are announced or what each
/// one addresses.
///
/// The protocol catalog is the modeled `ChannelProtocol` enum (exposed as
/// [`kvs::ops::types::CHANNEL_PROTOCOL_VALUES`]), so the rows cover `WEBRTC` — which the
/// issue did not cite — on a channel configured for ingestion, as that protocol requires.
/// The rows differ along which protocol repeats, how many times it does (up to the five
/// elements the member's `@length` admits at most), and how many distinct protocols the
/// multiset holds.
#[tokio::test]
async fn one_endpoint_is_reported_per_distinct_protocol_however_often_it_is_named() {
    let router = harness();
    let channel = "endpoint-protocol-set";
    let arn = create_channel(&router, channel).await;
    // `WEBRTC` is announced only for a channel configured for ingestion, which is a
    // mapping into a stream that retains data.
    let stream = "endpoint-protocol-set-stream";
    let stream_arn = create_stream(&router, stream, 24).await;
    wait_until_stream_active(&router, stream).await;
    wait_until_active(&router, channel).await;
    let answer = call(
        &router,
        "/updateMediaStorageConfiguration",
        serde_json::json!({
            "ChannelARN": arn.clone(),
            "MediaStorageConfiguration": { "Status": "ENABLED", "StreamARN": stream_arn }
        }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "configuring the channel for ingestion must be served, got {} with {:?}",
        answer.status, answer.body
    );

    // What each protocol resolves to, read once per protocol from a request that names it
    // alone: a repeated protocol must be answered with the very same address, not a
    // second one.
    let mut alone: std::collections::BTreeMap<&str, String> = std::collections::BTreeMap::new();
    for protocol in kvs::ops::types::CHANNEL_PROTOCOL_VALUES {
        let answer = endpoint_request(&router, &arn, &[protocol], "MASTER").await;
        assert_eq!(
            answer.status, 200,
            "case {protocol:?} alone: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let listed = answer.body["ResourceEndpointList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            listed.len(),
            1,
            "case {protocol:?} alone: expected one endpoint, got {listed:?}"
        );
        let reported = listed[0]["ResourceEndpoint"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !reported.is_empty(),
            "case {protocol:?} alone: expected an addressable endpoint, got {listed:?}"
        );
        alone.insert(protocol, reported);
    }

    // (case, the protocols the request names, the distinct protocols the answer carries)
    let rows: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        ("one protocol named twice", vec!["WSS", "WSS"], vec!["WSS"]),
        (
            "another protocol named twice",
            vec!["HTTPS", "HTTPS"],
            vec!["HTTPS"],
        ),
        (
            "the ingestion protocol named twice",
            vec!["WEBRTC", "WEBRTC"],
            vec!["WEBRTC"],
        ),
        (
            "one protocol filling the whole list",
            vec!["WSS", "WSS", "WSS", "WSS", "WSS"],
            vec!["WSS"],
        ),
        (
            "a repeat after another protocol",
            vec!["HTTPS", "WSS", "WSS"],
            vec!["HTTPS", "WSS"],
        ),
        (
            "a repeat before another protocol",
            vec!["WSS", "WSS", "HTTPS"],
            vec!["HTTPS", "WSS"],
        ),
        (
            "both protocols of a pair repeated, interleaved",
            vec!["WSS", "HTTPS", "WSS", "HTTPS"],
            vec!["HTTPS", "WSS"],
        ),
        (
            "every protocol, two of them repeated",
            vec!["WSS", "WEBRTC", "HTTPS", "WEBRTC", "WSS"],
            vec!["HTTPS", "WEBRTC", "WSS"],
        ),
    ];

    for (case, protocols, expected) in rows {
        let answer = endpoint_request(&router, &arn, &protocols, "MASTER").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let listed = answer.body["ResourceEndpointList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let announced: Vec<String> = listed
            .iter()
            .map(|entry| entry["Protocol"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            announced, expected,
            "case {case:?}: expected one endpoint per distinct protocol {expected:?}, got \
             {announced:?} in {listed:?}"
        );
        for (index, protocol) in expected.iter().enumerate() {
            let reported = listed[index]["ResourceEndpoint"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let expected_endpoint = alone
                .get(protocol)
                .unwrap_or_else(|| panic!("case {case:?}: {protocol} was read alone above"));
            assert_eq!(
                &reported, expected_endpoint,
                "case {case:?}: {protocol} must address {expected_endpoint:?}, got {reported:?}"
            );
        }
    }
}

/// RULE: `ListSignalingChannels` pages over the stored index in name order, filtered by
/// the modeled `ChannelNameCondition` (whose one `ComparisonOperator`, `BEGINS_WITH`,
/// makes it a name prefix), and emits a `NextToken` only while a channel is left over.
#[tokio::test]
async fn the_listing_pages_and_filters_over_the_stored_index() {
    let router = harness();
    // Names chosen so the prefixes partition them differently: two share `alpha`, one
    // shares only `al`, and one shares nothing.
    for name in ["alpha.one", "alpha.two", "al_other", "beta"] {
        create_channel(&router, name).await;
    }
    wait_for_activation();

    // (case, condition, expected names in order)
    let rows: Vec<(&str, serde_json::Value, Vec<&str>)> = vec![
        (
            "no condition at all",
            serde_json::json!({}),
            vec!["al_other", "alpha.one", "alpha.two", "beta"],
        ),
        (
            "a prefix two channels share",
            serde_json::json!({
                "ChannelNameCondition": {
                    "ComparisonOperator": "BEGINS_WITH", "ComparisonValue": "alpha"
                }
            }),
            vec!["alpha.one", "alpha.two"],
        ),
        (
            "a shorter prefix three channels share",
            serde_json::json!({
                "ChannelNameCondition": {
                    "ComparisonOperator": "BEGINS_WITH", "ComparisonValue": "al"
                }
            }),
            vec!["al_other", "alpha.one", "alpha.two"],
        ),
        (
            "a whole name as the prefix",
            serde_json::json!({
                "ChannelNameCondition": {
                    "ComparisonOperator": "BEGINS_WITH", "ComparisonValue": "beta"
                }
            }),
            vec!["beta"],
        ),
        (
            "a prefix no channel shares",
            serde_json::json!({
                "ChannelNameCondition": {
                    "ComparisonOperator": "BEGINS_WITH", "ComparisonValue": "gamma"
                }
            }),
            vec![],
        ),
    ];

    for (case, body, expected) in rows {
        let answer = call(&router, "/listSignalingChannels", body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let names: Vec<String> = answer.body["ChannelInfoList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry["ChannelName"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected {expected:?}, got {names:?}"
        );
        assert!(
            answer.body.get("NextToken").is_none_or(
                serde_json::Value::is_null
            ),
            "case {case:?}: a complete page carries no NextToken, got {:?}",
            answer.body
        );
    }

    // Paging with every page size from one to one past the index, walking the token
    // chain: the pages concatenate to the whole index, once each, in name order.
    for page_size in 1..=5 {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..6 {
            let mut body = serde_json::json!({ "MaxResults": page_size });
            if let (Some(target), Some(token)) = (body.as_object_mut(), token.as_deref()) {
                target.insert("NextToken".to_string(), serde_json::json!(token));
            }
            let answer = call(&router, "/listSignalingChannels", body).await;
            assert_eq!(
                answer.status, 200,
                "case page size {page_size}: expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            let page = answer.body["ChannelInfoList"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                page.len() <= page_size,
                "case page size {page_size}: a page must hold at most {page_size} entries, \
                 got {page:?}"
            );
            seen.extend(
                page.iter()
                    .map(|entry| entry["ChannelName"].as_str().unwrap_or("").to_string()),
            );
            token = answer.body["NextToken"].as_str().map(ToString::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            token, None,
            "case page size {page_size}: the token chain must terminate, got {token:?}"
        );
        assert_eq!(
            seen,
            vec!["al_other", "alpha.one", "alpha.two", "beta"],
            "case page size {page_size}: the pages must concatenate to the whole index, got \
             {seen:?}"
        );
    }
}

/// RULE: `ListTagsForResource` reports the tags the addressed resource carries — the map
/// the create stored, and an EMPTY map for a resource that carries none.
#[tokio::test]
async fn the_tag_reader_reports_the_tags_the_resource_carries() {
    let router = harness();

    // (case, Tags on the create, the map the reader must report)
    let rows: Vec<(&str, serde_json::Value, serde_json::Value)> = vec![
        (
            "no Tags member at all",
            serde_json::json!({}),
            serde_json::json!({}),
        ),
        (
            "an empty tag list",
            serde_json::json!({ "Tags": [] }),
            serde_json::json!({}),
        ),
        (
            "one tag",
            serde_json::json!({ "Tags": [{ "Key": "owner", "Value": "team" }] }),
            serde_json::json!({ "owner": "team" }),
        ),
        (
            "a tag whose value is empty, which TagValue admits",
            serde_json::json!({ "Tags": [{ "Key": "owner", "Value": "" }] }),
            serde_json::json!({ "owner": "" }),
        ),
        (
            "several tags",
            serde_json::json!({ "Tags": [
                { "Key": "owner", "Value": "team" },
                { "Key": "stage", "Value": "prod" },
                { "Key": "cost.center", "Value": "cc-1" }
            ] }),
            serde_json::json!({ "owner": "team", "stage": "prod", "cost.center": "cc-1" }),
        ),
        (
            "two entries under one key, the later winning",
            serde_json::json!({ "Tags": [
                { "Key": "owner", "Value": "first" },
                { "Key": "owner", "Value": "second" }
            ] }),
            serde_json::json!({ "owner": "second" }),
        ),
    ];

    for (index, (case, extra, expected)) in rows.into_iter().enumerate() {
        let name = format!("tagged-{index}");
        let arn = create_channel_with(&router, &name, extra).await;
        let answer = call(
            &router,
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": arn }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = answer
            .body
            .get("Tags")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected Tags {expected:?}, got {reported:?}"
        );
        // `Tags` and `NextToken` are the whole body: every tag of a resource fits in
        // one page, so no resume token is minted — and the member still reaches the
        // wire as JSON `null`, the form AWS answers this service's listings with, so a
        // client dereferencing it gets `null` rather than `undefined`.
        assert_eq!(
            answer.body,
            serde_json::json!({ "NextToken": null, "Tags": expected }),
            "case {case:?}: the whole response body must be the tag map and a null NextToken, got {:?}",
            answer.body
        );
    }
}

/// RULE: the three tagging operations keyed on a bare `ResourceARN` address whichever
/// resource the ARN names — the modeled `ResourceARN` pattern leaves the resource type
/// open (`…:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+`) and this service mints two of them, a
/// `channel` and a `stream` — so a tag written through one is read back through the
/// other, and an ARN that names neither is a missing resource (404).
#[tokio::test]
async fn the_tagging_operations_address_whichever_resource_the_arn_names() {
    let router = harness();

    let channel_arn = create_channel(&router, "tagged-channel").await;
    let stream_answer = call(
        &router,
        "/createStream",
        serde_json::json!({ "StreamName": "tagged-stream" }),
    )
    .await;
    assert_eq!(
        stream_answer.status, 200,
        "CreateStream failed with {:?}",
        stream_answer.body
    );
    let stream_arn = stream_answer.body["StreamARN"]
        .as_str()
        .expect("CreateStream returns a StreamARN")
        .to_string();
    wait_for_activation();

    // Both resource types this service mints, so the rule is proved on the type the
    // issue cited AND on the one it did not.
    for (case, arn) in [
        ("a signaling channel's ARN", channel_arn.clone()),
        ("a stream's ARN", stream_arn.clone()),
    ] {
        let answer = call(
            &router,
            "/TagResource",
            serde_json::json!({
                "ResourceARN": arn.clone(),
                "Tags": [
                    { "Key": "owner", "Value": "team" },
                    { "Key": "stage", "Value": "test" }
                ]
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: TagResource expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );

        let answer = call(
            &router,
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": arn.clone() }),
        )
        .await;
        assert_eq!(
            answer.body["Tags"],
            serde_json::json!({ "owner": "team", "stage": "test" }),
            "case {case:?}: the tags written must read back, got {:?}",
            answer.body
        );

        // A second write replaces one key's value and adds another, leaving the rest.
        let answer = call(
            &router,
            "/TagResource",
            serde_json::json!({
                "ResourceARN": arn.clone(),
                "Tags": [
                    { "Key": "stage", "Value": "prod" },
                    { "Key": "cost.center", "Value": "cc-1" }
                ]
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a second TagResource expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let answer = call(
            &router,
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": arn.clone() }),
        )
        .await;
        assert_eq!(
            answer.body["Tags"],
            serde_json::json!({ "owner": "team", "stage": "prod", "cost.center": "cc-1" }),
            "case {case:?}: a second write replaces a key and adds another, got {:?}",
            answer.body
        );

        // Untagging removes exactly the keys named — a key the resource does not carry
        // removes nothing and is not an error.
        let answer = call(
            &router,
            "/UntagResource",
            serde_json::json!({
                "ResourceARN": arn.clone(),
                "TagKeyList": ["stage", "never-set"]
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: UntagResource expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let answer = call(
            &router,
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": arn.clone() }),
        )
        .await;
        assert_eq!(
            answer.body["Tags"],
            serde_json::json!({ "owner": "team", "cost.center": "cc-1" }),
            "case {case:?}: untagging removes exactly the keys named, got {:?}",
            answer.body
        );
    }

    // An ARN that names no stored resource is a missing resource for all three, and a
    // write past the per-resource tag ceiling is refused with the modeled error and
    // leaves the tag map as it was.
    let absent = "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1";
    let rows: Vec<(&str, &str, serde_json::Value, u16, &str)> = vec![
        (
            "TagResource on an ARN that names nothing",
            "/TagResource",
            serde_json::json!({
                "ResourceARN": absent,
                "Tags": [{ "Key": "k", "Value": "v" }]
            }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "UntagResource on an ARN that names nothing",
            "/UntagResource",
            serde_json::json!({ "ResourceARN": absent, "TagKeyList": ["k"] }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "ListTagsForResource on an ARN that names nothing",
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": absent }),
            404,
            "ResourceNotFoundException",
        ),
    ];
    for (case, path, body, expected_status, expected_code) in rows {
        let answer = call(&router, path, body).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected HTTP {expected_status} {expected_code:?}, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // `MAX_TAGS_PER_RESOURCE` is the modeled `ResourceTags` maximum; the channel already
    // carries two keys, so a write of that many NEW keys crosses the ceiling.
    let over: Vec<serde_json::Value> = (0..kvs::state::MAX_TAGS_PER_RESOURCE)
        .map(|index| serde_json::json!({ "Key": format!("bulk{index}"), "Value": "v" }))
        .collect();
    let answer = call(
        &router,
        "/TagResource",
        serde_json::json!({ "ResourceARN": channel_arn.clone(), "Tags": over }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "TagsPerResourceExceededLimitException"),
        "a write past the per-resource tag ceiling is refused, got {} {:?}",
        answer.status,
        answer.body
    );
    let answer = call(
        &router,
        "/ListTagsForResource",
        serde_json::json!({ "ResourceARN": channel_arn }),
    )
    .await;
    assert_eq!(
        answer.body["Tags"],
        serde_json::json!({ "owner": "team", "cost.center": "cc-1" }),
        "a refused write must leave the tag map as it was, got {:?}",
        answer.body
    );
}

/// RULE: `UpdateSignalingChannel` replaces the channel's `SingleMasterConfiguration`
/// only when `CurrentVersion` is the stored version; it then re-mints the version and
/// leaves the channel in the non-terminal status the asynchronous update owes, with the
/// clock moving it back to `ACTIVE`.
///
/// The `MessageTtlSeconds` rows walk the modeled `range` (5..120) as the create's do:
/// each published bound, a value between them, and one past each bound, which the
/// boundary refuses.
#[tokio::test]
async fn an_update_honours_the_version_guard_and_stores_the_new_configuration() {
    let router = harness();
    let arn = create_channel(&router, "updatable").await;
    wait_for_activation();
    let mut version = describe_channel(&router, "updatable").await["Version"]
        .as_str()
        .expect("ChannelInfo carries a Version")
        .to_string();

    // A stale version is refused and the record, its TTL and its version are untouched.
    let answer = call(
        &router,
        "/updateSignalingChannel",
        serde_json::json!({
            "ChannelARN": arn.clone(),
            "CurrentVersion": "stale1",
            "SingleMasterConfiguration": { "MessageTtlSeconds": 30 }
        }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "VersionMismatchException"),
        "a stale CurrentVersion must be refused, got {} {:?}",
        answer.status,
        answer.body
    );
    let info = describe_channel(&router, "updatable").await;
    assert_eq!(
        (
            info["SingleMasterConfiguration"]["MessageTtlSeconds"].clone(),
            info["Version"].clone()
        ),
        (
            serde_json::json!(kvs::state::DEFAULT_MESSAGE_TTL_SECONDS),
            serde_json::json!(version.clone())
        ),
        "a refused update must change nothing, got {info:?}"
    );

    // (case, the TTL the update names, expected status, the TTL stored afterwards)
    let rows: Vec<(&str, i64, u16, i64)> = vec![
        ("the published minimum TTL", 5, 200, 5),
        ("a TTL between the bounds", 73, 200, 73),
        ("the published maximum TTL", 120, 200, 120),
        ("one below the published minimum TTL", 4, 400, 120),
        ("one above the published maximum TTL", 121, 400, 120),
    ];

    for (case, ttl, expected_status, expected_stored) in rows {
        let answer = call(
            &router,
            "/updateSignalingChannel",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "CurrentVersion": version.clone(),
                "SingleMasterConfiguration": { "MessageTtlSeconds": ttl }
            }),
        )
        .await;
        assert_eq!(
            answer.status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} with {:?}",
            answer.status, answer.body
        );
        if expected_status == 200 {
            // The update is asynchronous, so the channel is left in the transient status
            // the clock owes ACTIVE.
            let info = describe_channel(&router, "updatable").await;
            assert_eq!(
                info["ChannelStatus"], "UPDATING",
                "case {case:?}: a channel read straight after its update is UPDATING: {info:?}"
            );
            wait_for_activation();
        }
        let info = describe_channel(&router, "updatable").await;
        assert_eq!(
            info["SingleMasterConfiguration"]["MessageTtlSeconds"],
            serde_json::json!(expected_stored),
            "case {case:?}: expected the stored TTL to be {expected_stored}, got {info:?}"
        );
        assert_eq!(
            info["ChannelStatus"], "ACTIVE",
            "case {case:?}: the clock owes the channel ACTIVE: {info:?}"
        );
        let next = info["Version"]
            .as_str()
            .expect("ChannelInfo carries a Version")
            .to_string();
        if expected_status == 200 {
            assert_ne!(
                next, version,
                "case {case:?}: a successful update re-mints the Version, got {next:?} twice"
            );
        } else {
            assert_eq!(
                next, version,
                "case {case:?}: a refused update leaves the Version alone, got {next:?}"
            );
        }
        version = next;
    }

    // An update of a channel that is not in the store is a missing resource.
    let answer = call(
        &router,
        "/updateSignalingChannel",
        serde_json::json!({
            "ChannelARN": "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent/1",
            "CurrentVersion": version
        }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "updating a channel that is not in the store: got {} {:?}",
        answer.status,
        answer.body
    );
}

/// What this service answers when a write addresses a channel the store holds in a
/// status other than `ACTIVE`, from [`kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE`]. Spelled
/// out so the assertion is on the bytes a client reads.
const CHANNEL_NOT_ACTIVE: &str = "The requested channel is not active.";

/// How a row drives the channel out of `ACTIVE` before it updates it: the two
/// non-terminal statuses a channel record carries.
#[derive(Debug, Clone, Copy)]
enum ChannelNotActive {
    /// Inside the creation window — `CreateSignalingChannel` "is an asynchronous
    /// operation", so the record reports `CREATING` until the clock owes it `ACTIVE`.
    Creating,
    /// Inside the window its own accepted update leaves it in, which is `UPDATING`.
    Updating,
}

/// RULE: a WRITE of a stored signaling channel is served only while the record is
/// `ACTIVE`; a channel the store holds in any other status is the modeled
/// `ResourceInUseException` (HTTP 400) carrying this surface's non-active sentence, and
/// nothing of the record moves — neither its configuration nor its `Version`. That
/// status is exactly the condition the model documents the error for ("if the provided
/// input StreamARN or ChannelARN is not in Active status … The DescribeSignalingChannel
/// API to determine the status of the resource").
///
/// The rows differ along which non-terminal status the channel is in, the FORM of the
/// write (a `SingleMasterConfiguration` naming each published `MessageTtlSeconds` bound,
/// and a request naming no configuration at all), and whether the version quoted is the
/// live one or one the channel never carried — the state gate is read BEFORE the version
/// guard, as the delete's is.
#[tokio::test]
async fn an_update_of_a_channel_that_is_not_active_is_refused_as_in_use() {
    let router = harness();

    // (case, the status driven into, the configuration the update carries, a live or a
    // stale `CurrentVersion`)
    let rows: Vec<(&str, ChannelNotActive, Option<i64>, bool)> = vec![
        (
            "a creation the clock has not settled, the published minimum TTL",
            ChannelNotActive::Creating,
            Some(5),
            false,
        ),
        (
            "a creation the clock has not settled, no configuration at all",
            ChannelNotActive::Creating,
            None,
            false,
        ),
        (
            "a creation the clock has not settled, with a version it never carried",
            ChannelNotActive::Creating,
            Some(73),
            true,
        ),
        (
            "an update already under way, the published maximum TTL",
            ChannelNotActive::Updating,
            Some(120),
            false,
        ),
        (
            "an update already under way, with a version it never carried",
            ChannelNotActive::Updating,
            Some(30),
            true,
        ),
    ];

    for (index, (case, not_active, ttl, stale)) in rows.into_iter().enumerate() {
        let name = format!("channel-state-gate-{index}");
        let arn = create_channel(&router, &name).await;
        if matches!(not_active, ChannelNotActive::Updating) {
            // An accepted update is what leaves the channel in `UPDATING`, so the row
            // starts from `ACTIVE` and then spends one update of its own.
            let live = wait_until_active(&router, &name).await;
            let answer = call(
                &router,
                "/updateSignalingChannel",
                serde_json::json!({
                    "ChannelARN": arn.clone(),
                    "CurrentVersion": live,
                    "SingleMasterConfiguration": { "MessageTtlSeconds": 60 }
                }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the update that drives UPDATING: got {} {:?}",
                answer.status, answer.body
            );
        }

        let before = describe_channel(&router, &name).await;
        let expected_status = match not_active {
            ChannelNotActive::Creating => "CREATING",
            ChannelNotActive::Updating => "UPDATING",
        };
        assert_eq!(
            before["ChannelStatus"], expected_status,
            "case {case:?}: the row must drive the channel into {expected_status}, got \
             {before:?}"
        );
        let live = before["Version"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: ChannelInfo carries a Version"))
            .to_string();

        let mut request = serde_json::json!({
            "ChannelARN": arn.clone(),
            "CurrentVersion": if stale { "notthisversion1".to_string() } else { live.clone() },
        });
        if let Some(ttl) = ttl {
            request["SingleMasterConfiguration"] =
                serde_json::json!({ "MessageTtlSeconds": ttl });
        }
        let answer = call(&router, "/updateSignalingChannel", request).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: expected HTTP 400 ResourceInUseException, got {} {:?}",
            answer.status,
            answer.body
        );
        let actual = answer.message();
        assert_eq!(
            actual, CHANNEL_NOT_ACTIVE,
            "case {case:?}: expected Message {CHANNEL_NOT_ACTIVE:?}, got {actual:?}"
        );

        // The refusal wrote nothing: the configuration the channel carries and the
        // version a caller has to quote are the ones it had before the call.
        let after = describe_channel(&router, &name).await;
        assert_eq!(
            (
                after["SingleMasterConfiguration"]["MessageTtlSeconds"].clone(),
                after["Version"].clone()
            ),
            (
                before["SingleMasterConfiguration"]["MessageTtlSeconds"].clone(),
                serde_json::json!(live.clone())
            ),
            "case {case:?}: a refused update must change nothing, expected {before:?}, got \
             {after:?}"
        );

        // And the gate is on the STATUS alone: once the clock has settled the record,
        // the same write with the live version is served.
        let settled = wait_until_active(&router, &name).await;
        let answer = call(
            &router,
            "/updateSignalingChannel",
            serde_json::json!({
                "ChannelARN": arn,
                "CurrentVersion": settled,
                "SingleMasterConfiguration": { "MessageTtlSeconds": ttl.unwrap_or(45) }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the settled channel must serve the same write: got {} {:?}",
            answer.status, answer.body
        );
    }
}

/// RULE: a delete guarded by `CurrentVersion` marks the channel for deletion only when
/// the version it names is the stored one; a stale version leaves the record intact, and
/// an absent one deletes the most recent version.
#[tokio::test]
async fn a_delete_honours_the_version_guard() {
    let router = harness();

    let guarded = create_channel(&router, "guarded").await;
    wait_for_activation();
    let version = describe_channel(&router, "guarded").await["Version"]
        .as_str()
        .expect("ChannelInfo carries a Version")
        .to_string();

    // A stale version is refused and the channel survives.
    let answer = call(
        &router,
        "/deleteSignalingChannel",
        serde_json::json!({ "ChannelARN": guarded.clone(), "CurrentVersion": "0" }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "VersionMismatchException"),
        "a stale CurrentVersion must be refused, got {} {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        describe_channel(&router, "guarded").await["Version"],
        serde_json::json!(version.clone()),
        "a refused delete must leave the record, and its version, intact"
    );

    // The stored version marks it for deletion, and a repeat of the same delete is the
    // deletion already under way rather than a missing resource or a second success.
    for (case, expected_status, expected_code) in [
        ("the first delete", 200, ""),
        ("the second delete of the same ARN", 400, "ResourceInUseException"),
    ] {
        let answer = call(
            &router,
            "/deleteSignalingChannel",
            serde_json::json!({ "ChannelARN": guarded.clone(), "CurrentVersion": version.clone() }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected HTTP {expected_status} {expected_code:?}, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // A delete naming no version deletes the most recent one, and the record is gone once
    // the clock owes its removal.
    let unguarded = create_channel(&router, "unguarded").await;
    let answer = call(
        &router,
        "/deleteSignalingChannel",
        serde_json::json!({ "ChannelARN": unguarded }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "a delete naming no CurrentVersion deletes the most recent version, got {} with {:?}",
        answer.status, answer.body
    );
    wait_until_channel_gone(&router, "unguarded").await;
    let answer = call(
        &router,
        "/describeSignalingChannel",
        serde_json::json!({ "ChannelName": "unguarded" }),
    )
    .await;
    assert_eq!(
        answer.status, 404,
        "a removed channel must not read back, got {} with {:?}",
        answer.status, answer.body
    );
}

/// RULE: a channel's `ChannelARN` and `Version` satisfy the modeled `@pattern`s their
/// shapes carry — proved by feeding each generated value BACK IN through an input member
/// that carries the same pattern, so the boundary validator is the oracle rather than a
/// regex written here.
#[tokio::test]
async fn the_minted_arn_and_version_satisfy_their_modeled_patterns() {
    let router = harness();

    // Names chosen along what `ChannelName`'s pattern `^[a-zA-Z0-9_.-]+$` admits: the
    // separators, the digits, the case, and its one-character minimum length.
    let names = [
        "a",
        "simple",
        "with-hyphens",
        "with_underscores",
        "with.dots",
        "MiXeDcAsE",
        "0123456789",
        "all_of.the-SEPARATORS.0",
    ];

    for name in names {
        let arn = create_channel(&router, name).await;
        let info = describe_channel(&router, name).await;
        let version = info["Version"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: ChannelInfo carries a Version: {info:?}"))
            .to_string();

        // `DeleteSignalingChannel` takes `ChannelARN` (the ResourceARN pattern) and
        // `CurrentVersion` (the Version pattern), so a value outside either one is
        // refused at the boundary before the handler runs.
        let answer = call(
            &router,
            "/deleteSignalingChannel",
            serde_json::json!({ "ChannelARN": arn.clone(), "CurrentVersion": version.clone() }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {name:?}: the minted ChannelARN {arn:?} and Version {version:?} must satisfy \
             the patterns their shapes carry, got {} with {:?}",
            answer.status, answer.body
        );
    }
}

/// The sentence this service refuses a channel mutation quoting a stale `CurrentVersion`
/// with. Wholly fixed text: it names the two versions it compared without quoting
/// either, which is why every row below expects the very same string.
const CHANNEL_VERSION_MISMATCH: &str =
    "The provided channel version does not match the existing channel version.";

/// The same failure on the STREAM surface, which the channel sentence is the companion
/// of: the resource whose versions were compared is what differs between the two.
const STREAM_VERSION_MISMATCH: &str =
    "The provided stream version does not match the existing stream version.";

/// The sentence a `WEBRTC` endpoint request on a channel with no media-storage
/// configuration is refused with: fixed text naming the configuration that is missing
/// and the protocol that requires it.
const WEBRTC_WITHOUT_MEDIA_STORAGE: &str =
    "MediaStorageConfiguration is required for WEBRTC protocol";

/// The `ResourceNotFoundException` sentence for an ARN naming a resource of `kind` that
/// resolves to nothing. The resource word is the one the ARN's own resource segment
/// names — the resource field the modeled `ResourceARN` pattern leaves open
/// (`…:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+`, from
/// `smithy_query(query="shape", shape="ResourceARN")`), which this service writes as
/// `channel/<name>/<millis>` and `stream/<name>/<millis>`.
fn not_found_sentence(kind: &str) -> String {
    format!("The requested {kind} is not found or not active.")
}

/// Create a stream carrying `retention` hours of data retention, and return its
/// `StreamARN` — the other resource kind a `ResourceARN` addresses.
async fn create_stream(router: &MultiServiceRouter, name: &str, retention: i32) -> String {
    let answer = call(
        router,
        "/createStream",
        serde_json::json!({ "StreamName": name, "DataRetentionInHours": retention }),
    )
    .await;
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

/// The ARN of a resource that is NOT stored, built from a stored one by moving its
/// trailing creation-instant segment: same account, region, kind and name, different
/// resource.
fn arn_of_another_instant(arn: &str) -> String {
    let (prefix, _) = arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a minted ARN ends in its creation instant, got {arn:?}"));
    format!("{prefix}/1")
}

/// RULE: a mutation guarded by `CurrentVersion` refuses a version that is not the stored
/// one with `VersionMismatchException` carrying the fixed version-conflict sentence of
/// the resource kind it addresses — the same sentence for every such request, with no
/// name, ARN or version string interpolated — and the stored record is left untouched.
#[tokio::test]
async fn a_guarded_channel_mutation_refuses_a_stale_version_with_the_channel_sentence() {
    let router = harness();

    // Rows differ along the rejected version's shape: one the channel never carried, the
    // shortest and the longest the model's `Version` allows (`@length` 1..64, `@pattern`
    // `^[a-zA-Z0-9]+$`), and a mixed-case one.
    let rows: Vec<(&str, String)> = vec![
        (
            "a version the channel never carried",
            "notthisversion1".to_string(),
        ),
        ("the shortest version the model allows", "7".to_string()),
        ("the longest version the model allows", "v".repeat(64)),
        ("a mixed-case alphanumeric version", "Zz0099Aa".to_string()),
    ];

    for (index, (case, stale)) in rows.into_iter().enumerate() {
        let name = format!("channel-version-guard-{index}");
        let arn = create_channel(&router, &name).await;
        // `CreateSignalingChannel` is asynchronous and a write of the stored channel is
        // served in `ACTIVE` only, so the version guard is reached from that status.
        wait_until_active(&router, &name).await;
        let stored = describe_channel(&router, &name).await["Version"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: ChannelInfo carries a Version"))
            .to_string();

        // Both channel mutations that take a version word the refusal the same way: one
        // sentence per failure class, not one per operation.
        for (operation, path, body) in [
            (
                "UpdateSignalingChannel",
                "/updateSignalingChannel",
                serde_json::json!({
                    "ChannelARN": arn.clone(),
                    "CurrentVersion": stale.clone(),
                    "SingleMasterConfiguration": { "MessageTtlSeconds": 30 }
                }),
            ),
            (
                "DeleteSignalingChannel",
                "/deleteSignalingChannel",
                serde_json::json!({ "ChannelARN": arn.clone(), "CurrentVersion": stale.clone() }),
            ),
        ] {
            let answer = call(&router, path, body).await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (400, "VersionMismatchException"),
                "case {case:?} on {operation}: expected HTTP 400 VersionMismatchException, \
                 got {} {:?}",
                answer.status,
                answer.body
            );
            let actual = answer.message();
            assert_eq!(
                actual, CHANNEL_VERSION_MISMATCH,
                "case {case:?} on {operation}: expected Message \
                 {CHANNEL_VERSION_MISMATCH:?}, got {actual:?}"
            );
            // The sentence is fixed, so neither the rejected version, the stored one nor
            // the addressed channel appears in it.
            for (part, value) in [
                ("the rejected version", stale.as_str()),
                ("the stored version", stored.as_str()),
                ("the channel name", name.as_str()),
            ] {
                assert!(
                    !actual.contains(value),
                    "case {case:?} on {operation}: the fixed sentence must not quote {part} \
                     {value:?}, got {actual:?}"
                );
            }
        }

        // Both refusals left the record exactly as it was.
        let info = describe_channel(&router, &name).await;
        assert_eq!(
            (
                info["Version"].clone(),
                info["SingleMasterConfiguration"]["MessageTtlSeconds"].clone()
            ),
            (
                serde_json::json!(stored),
                serde_json::json!(kvs::state::DEFAULT_MESSAGE_TTL_SECONDS)
            ),
            "case {case:?}: a refused mutation must change nothing, got {info:?}"
        );
    }

    // The stream surface words the same failure for ITS resource, so the two sentences
    // differ only in the resource whose versions were compared.
    create_stream(&router, "version-sentence-stream", 24).await;
    // The stream's own writes carry the same state gate, so the version guard is reached
    // from `ACTIVE` here too.
    wait_until_stream_active(&router, "version-sentence-stream").await;
    let answer = call(
        &router,
        "/updateDataRetention",
        serde_json::json!({
            "StreamName": "version-sentence-stream",
            "CurrentVersion": "notthisversion1",
            "Operation": "INCREASE_DATA_RETENTION",
            "DataRetentionChangeInHours": 1
        }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (400, "VersionMismatchException"),
        "case \"a stale version on the stream surface\": expected HTTP 400 \
         VersionMismatchException, got {} {:?}",
        answer.status,
        answer.body
    );
    let actual = answer.message();
    assert_eq!(
        actual, STREAM_VERSION_MISMATCH,
        "case \"a stale version on the stream surface\": expected Message \
         {STREAM_VERSION_MISMATCH:?}, got {actual:?}"
    );
}

/// RULE: an endpoint request that leaves a member the resolution needs unnamed is refused
/// with `InvalidArgumentException` naming that member and the TYPE of the channel it
/// addresses, read off the stored record — and the `Role` refusal names the protocol the
/// request asked for as well, since the endpoint a protocol resolves to is the one for
/// the caller's role.
#[tokio::test]
async fn an_endpoint_request_missing_a_member_names_it_and_the_channel_type() {
    let router = harness();

    // The channel types a stored record can carry — the subset of the modeled
    // `ChannelType` values this service serves (`kvs::state::SUPPORTED_CHANNEL_TYPES`),
    // since a create naming any other is refused — so the sentence's channel type is shown
    // to come from the addressed record rather than being fixed.
    for channel_type in kvs::state::SUPPORTED_CHANNEL_TYPES {
        let name = format!("endpoint-members-{channel_type}");
        let arn = create_channel_with(
            &router,
            &name,
            serde_json::json!({ "ChannelType": channel_type }),
        )
        .await;

        // (case, the endpoint configuration the request carries, the expected sentence)
        let rows: Vec<(&str, Option<serde_json::Value>, String)> = vec![
            (
                "no endpoint configuration at all",
                None,
                format!(
                    "SingleMasterChannelEndpointConfiguration is required for \
                     {channel_type} channels."
                ),
            ),
            (
                "an empty endpoint configuration",
                Some(serde_json::json!({})),
                format!("Protocols is required for {channel_type} channels."),
            ),
            (
                "a role but no protocols",
                Some(serde_json::json!({ "Role": "MASTER" })),
                format!("Protocols is required for {channel_type} channels."),
            ),
            (
                "the websocket protocol but no role",
                Some(serde_json::json!({ "Protocols": ["WSS"] })),
                format!(
                    "Role is required for {channel_type} channels requests for WSS protocol."
                ),
            ),
            (
                "the HTTPS protocol but no role",
                Some(serde_json::json!({ "Protocols": ["HTTPS"] })),
                format!(
                    "Role is required for {channel_type} channels requests for HTTPS protocol."
                ),
            ),
            (
                "two protocols and no role",
                Some(serde_json::json!({ "Protocols": ["WSS", "HTTPS"] })),
                format!(
                    "Role is required for {channel_type} channels requests for WSS protocol."
                ),
            ),
            (
                "the same two in the other order, and no role",
                Some(serde_json::json!({ "Protocols": ["HTTPS", "WSS"] })),
                format!(
                    "Role is required for {channel_type} channels requests for HTTPS protocol."
                ),
            ),
        ];

        for (case, configuration, expected) in rows {
            let mut request = serde_json::json!({ "ChannelARN": arn.clone() });
            if let (Some(target), Some(configuration)) = (request.as_object_mut(), configuration) {
                target.insert(
                    "SingleMasterChannelEndpointConfiguration".to_string(),
                    configuration,
                );
            }
            let answer = call(&router, "/getSignalingChannelEndpoint", request).await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (400, "InvalidArgumentException"),
                "case {case:?} on a {channel_type} channel: expected HTTP 400 \
                 InvalidArgumentException, got {} {:?}",
                answer.status,
                answer.body
            );
            let actual = answer.message();
            assert_eq!(
                actual, expected,
                "case {case:?} on a {channel_type} channel: expected Message {expected:?}, \
                 got {actual:?}"
            );
        }
    }
}

/// RULE: an operation keyed on a bare `ResourceARN` addresses whichever resource kind
/// that ARN's resource segment names, so an ARN that resolves to no stored resource is
/// refused with HTTP 404 `ResourceNotFoundException` whose sentence names THAT kind.
#[tokio::test]
async fn an_arn_keyed_refusal_names_the_resource_kind_the_arn_names() {
    let router = harness();

    // One stored resource of each kind, so the only reason an ARN below resolves to
    // nothing is the ARN itself.
    let channel_arn = create_channel(&router, "tagged-channel").await;
    let stream_arn = create_stream(&router, "tagged-stream", 24).await;

    // (case, the ARN, the resource kind its resource segment names)
    let arns: Vec<(&str, String, &str)> = vec![
        (
            "a channel ARN naming no stored channel",
            "arn:aws:kinesisvideo:us-east-1:000000000000:channel/absent-channel/1700000000000"
                .to_string(),
            "channel",
        ),
        (
            "a stream ARN naming no stored stream",
            "arn:aws:kinesisvideo:us-east-1:000000000000:stream/absent-stream/1700000000000"
                .to_string(),
            "stream",
        ),
        (
            "a channel ARN whose name is stored but whose ARN is not",
            arn_of_another_instant(&channel_arn),
            "channel",
        ),
        (
            "a stream ARN whose name is stored but whose ARN is not",
            arn_of_another_instant(&stream_arn),
            "stream",
        ),
        (
            "a stream ARN of another region",
            "arn:aws:kinesisvideo:eu-west-1:000000000000:stream/tagged-stream/1700000000000"
                .to_string(),
            "stream",
        ),
    ];

    // The three operations the model keys on a bare `ResourceARN`.
    let operations: Vec<(&str, &str, serde_json::Value)> = vec![
        (
            "ListTagsForResource",
            "/ListTagsForResource",
            serde_json::json!({}),
        ),
        (
            "TagResource",
            "/TagResource",
            serde_json::json!({ "Tags": [{ "Key": "k", "Value": "v" }] }),
        ),
        (
            "UntagResource",
            "/UntagResource",
            serde_json::json!({ "TagKeyList": ["k"] }),
        ),
    ];

    for (case, arn, kind) in arns {
        for (operation, path, extra) in &operations {
            let mut request = serde_json::json!({ "ResourceARN": arn.clone() });
            if let (Some(target), Some(source)) = (request.as_object_mut(), extra.as_object()) {
                for (key, value) in source {
                    target.insert(key.clone(), value.clone());
                }
            }
            let answer = call(&router, path, request).await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} on {operation}: expected HTTP 404 ResourceNotFoundException, \
                 got {} {:?}",
                answer.status,
                answer.body
            );
            let expected = not_found_sentence(kind);
            let actual = answer.message();
            assert_eq!(
                actual, expected,
                "case {case:?} on {operation}: expected Message {expected:?}, got {actual:?}"
            );
        }
    }

    // The ARNs that DO resolve are still read: the kind is read off the ARN for the
    // refusal only, and resolution is unchanged.
    for (case, arn) in [
        ("the stored channel's ARN", channel_arn),
        ("the stored stream's ARN", stream_arn),
    ] {
        let answer = call(
            &router,
            "/ListTagsForResource",
            serde_json::json!({ "ResourceARN": arn }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an ARN that names a stored resource must be read, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["Tags"],
            serde_json::json!({}),
            "case {case:?}: an untagged resource reports an empty map, got {:?}",
            answer.body
        );
    }
}

/// RULE: a create under a name this account and region already holds is refused with
/// `ResourceInUseException` whose sentence names the resource kind and the requested
/// name, and nothing else.
#[tokio::test]
async fn a_duplicate_create_names_the_resource_kind_and_the_requested_name() {
    let router = harness();

    // Names differ along what the `ChannelName`/`StreamName` pattern
    // `^[a-zA-Z0-9_.-]+$` admits: its one-character minimum, the separators, the digits
    // and the case.
    for name in ["a", "dup.name-0", "MiXeD_case", "0123456789"] {
        // (case, the create's path, the name member, the sentence's resource word)
        for (operation, path, member, kind) in [
            (
                "CreateSignalingChannel",
                "/createSignalingChannel",
                "ChannelName",
                "channel",
            ),
            ("CreateStream", "/createStream", "StreamName", "stream"),
        ] {
            let request = serde_json::json!({ member: name });
            let answer = call(&router, path, request.clone()).await;
            assert_eq!(
                answer.status, 200,
                "case {name:?} on {operation}: the first create must be stored, got {} {:?}",
                answer.status, answer.body
            );

            let answer = call(&router, path, request).await;
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (400, "ResourceInUseException"),
                "case {name:?} on {operation}: expected HTTP 400 ResourceInUseException, \
                 got {} {:?}",
                answer.status,
                answer.body
            );
            let expected = format!("The {kind} {name} already exists.");
            let actual = answer.message();
            assert_eq!(
                actual, expected,
                "case {name:?} on {operation}: expected Message {expected:?}, got {actual:?}"
            );
        }
    }
}

/// RULE: a `WEBRTC` endpoint request on a channel that is not configured for ingestion is
/// refused with `InvalidArgumentException` naming the media-storage configuration it
/// requires, wherever `WEBRTC` sits in the requested protocols; the protocols that need
/// no such configuration are served, one endpoint each, listed by protocol value.
#[tokio::test]
async fn a_webrtc_request_without_media_storage_names_the_configuration_it_requires() {
    let router = harness();
    let arn = create_channel(&router, "webrtc-precondition").await;
    // Endpoints are announced only for a channel in `ACTIVE` status, so the cases below —
    // which are about the channel's media-storage configuration and about the protocols
    // that need none — start from a channel that has reached it.
    wait_until_active(&router, "webrtc-precondition").await;

    // Rows differ along where `WEBRTC` sits among the requested protocols, how many
    // protocols are asked for, and the `Role` the request names — the refusal is the
    // channel's missing configuration, so none of them changes it.
    let rows: Vec<(&str, Vec<&str>, &str)> = vec![
        ("WEBRTC alone, for the master", vec!["WEBRTC"], "MASTER"),
        ("WEBRTC alone, for a viewer", vec!["WEBRTC"], "VIEWER"),
        ("WEBRTC after another protocol", vec!["WSS", "WEBRTC"], "MASTER"),
        ("WEBRTC before another protocol", vec!["WEBRTC", "HTTPS"], "VIEWER"),
        (
            "WEBRTC between both others",
            vec!["HTTPS", "WEBRTC", "WSS"],
            "MASTER",
        ),
    ];

    for (case, protocols, role) in rows {
        let answer = call(
            &router,
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": {
                    "Protocols": protocols, "Role": role
                }
            }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "InvalidArgumentException"),
            "case {case:?}: expected HTTP 400 InvalidArgumentException, got {} {:?}",
            answer.status,
            answer.body
        );
        let actual = answer.message();
        assert_eq!(
            actual, WEBRTC_WITHOUT_MEDIA_STORAGE,
            "case {case:?}: expected Message {WEBRTC_WITHOUT_MEDIA_STORAGE:?}, got {actual:?}"
        );
    }

    // The protocols that need no media-storage configuration are served, by protocol
    // value: the same set comes back in the same order whichever order it was asked in.
    for (case, protocols, expected) in [
        (
            "both signaling protocols, HTTPS named first",
            vec!["HTTPS", "WSS"],
            vec!["HTTPS", "WSS"],
        ),
        (
            "both signaling protocols, the websocket named first",
            vec!["WSS", "HTTPS"],
            vec!["HTTPS", "WSS"],
        ),
        ("one protocol only", vec!["HTTPS"], vec!["HTTPS"]),
    ] {
        let answer = call(
            &router,
            "/getSignalingChannelEndpoint",
            serde_json::json!({
                "ChannelARN": arn.clone(),
                "SingleMasterChannelEndpointConfiguration": {
                    "Protocols": protocols.clone(), "Role": "MASTER"
                }
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?}",
            answer.status, answer.body
        );
        let reported: Vec<String> = answer.body["ResourceEndpointList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|item| item["Protocol"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the endpoints {expected:?}, got {:?}",
            answer.body
        );
    }
}

/// One endpoint request for `arn`, asking for `protocols` in the caller's `role`.
async fn endpoint_request(
    router: &MultiServiceRouter,
    arn: &str,
    protocols: &[&str],
    role: &str,
) -> Answer {
    call(
        router,
        "/getSignalingChannelEndpoint",
        serde_json::json!({
            "ChannelARN": arn,
            "SingleMasterChannelEndpointConfiguration": {
                "Protocols": protocols, "Role": role
            }
        }),
    )
    .await
}

/// Put the stored channel `name` into `status`, and leave it there by clearing the instant
/// the clock would otherwise settle: the statuses this surface refuses for are the
/// transient ones, so a case states the rule from the status itself rather than from how
/// much real time has passed since a create.
fn set_channel_status(engine: &engine::InMemoryEngine, name: &str, status: &str) {
    let state = kvs::state::service_state(engine)
        .unwrap_or_else(|| panic!("case {name:?}: the service store must be reachable"));
    let mut store = state.lock();
    let channel = store
        .signaling_channels
        .get_mut(name)
        .unwrap_or_else(|| panic!("case {name:?}: the created channel must be in the store"));
    channel.status = status.to_string();
    channel.activates_at = None;
}

/// RULE: an endpoint is announced only for a signaling channel in `ACTIVE` status — an
/// address a client goes on to dial is not handed out for a record whose move out of a
/// transient status the clock still owes — so a channel in any other status the modeled
/// `Status` enum carries is refused with the modeled `ResourceInUseException` (HTTP 400),
/// the error whose documentation names that very condition, and the same request is served
/// once the channel is `ACTIVE`.
#[tokio::test]
async fn endpoints_are_announced_only_for_a_channel_in_active_status() {
    let (engine, router) = harness_with_engine();
    let name = "endpoint-status";
    let arn = create_channel(&router, name).await;
    let version = wait_until_active(&router, name).await;

    // The rows differ in what the request ASKS for — the protocol values, how many of
    // them, and which end of the `SINGLE_MASTER` pair asks — because the rule is about the
    // channel's status and about nothing in the request.
    let requests: Vec<(&str, Vec<&str>, &str, Vec<&str>)> = vec![
        (
            "one HTTPS endpoint for the master",
            vec!["HTTPS"],
            "MASTER",
            vec!["HTTPS"],
        ),
        (
            "one websocket endpoint for a viewer",
            vec!["WSS"],
            "VIEWER",
            vec!["WSS"],
        ),
        (
            "both signaling protocols at once",
            vec!["WSS", "HTTPS"],
            "MASTER",
            vec!["HTTPS", "WSS"],
        ),
        (
            "the same two named in the other order",
            vec!["HTTPS", "WSS"],
            "VIEWER",
            vec!["HTTPS", "WSS"],
        ),
    ];

    // Every value of the modeled `Status` enum — `kvs::ops::types::STATUS_VALUES`, from
    // `smithy_query(query="shape", shape="Status")` — so the one served status is shown
    // against each of the others, including the two a channel of this service really
    // passes through (`CREATING` after its create, `UPDATING` after an update).
    for status in kvs::ops::types::STATUS_VALUES {
        set_channel_status(&engine, name, status);

        for (case, protocols, role, expected) in &requests {
            let answer = endpoint_request(&router, &arn, protocols, role).await;
            if *status == "ACTIVE" {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} on a channel in {status}: expected HTTP 200, got {} {:?}",
                    answer.status, answer.body
                );
                let reported: Vec<String> = answer.body["ResourceEndpointList"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(|item| item["Protocol"].as_str().unwrap_or_default().to_string())
                    .collect();
                assert_eq!(
                    reported, *expected,
                    "case {case:?} on a channel in {status}: expected the endpoints \
                     {expected:?}, got {reported:?}"
                );
            } else {
                assert_eq!(
                    (answer.status, answer.error_code().as_str()),
                    (400, "ResourceInUseException"),
                    "case {case:?} on a channel in {status}: expected HTTP 400 \
                     ResourceInUseException, got {} {:?}",
                    answer.status,
                    answer.body
                );
                let actual = answer.message();
                assert_eq!(
                    actual,
                    kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE,
                    "case {case:?} on a channel in {status}: expected Message {:?}, got \
                     {actual:?}",
                    kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE
                );
                assert_eq!(
                    answer.error_type, "ResourceInUseException",
                    "case {case:?} on a channel in {status}: a restJson1 error names its \
                     shape in x-amzn-errortype, got {:?}",
                    answer.error_type
                );
            }

            // Announcing an endpoint reports state, so neither the answer above nor the
            // refusal moved the record: the status a case set is the status the next
            // caller reads, and the version the create minted is untouched.
            let info = describe_channel(&router, name).await;
            assert_eq!(
                info["ChannelStatus"], *status,
                "case {case:?} on a channel in {status}: an endpoint request must leave the \
                 stored status alone, got {info:?}"
            );
            assert_eq!(
                info["Version"], version,
                "case {case:?} on a channel in {status}: an endpoint request must mint no \
                 version, got {info:?}"
            );
        }
    }
}

/// RULE, over the statuses the SERVICE itself produces: the asynchronous create leaves a
/// channel in `CREATING` and the asynchronous update leaves it in `UPDATING`, so an
/// endpoint request issued before the clock owes the channel `ACTIVE` is refused as in
/// use, and the very same request is served once the channel has reached `ACTIVE`.
#[tokio::test]
async fn an_endpoint_request_before_a_channel_is_active_is_refused_as_in_use() {
    let router = harness();
    let name = "endpoint-activation-window";
    let arn = create_channel(&router, name).await;

    // The window ends at an instant the clock owes, which no case may assert the timing of:
    // what holds at EVERY instant is the pair — either the channel was still in a
    // transient status and the request was refused as in use, or it had already reached
    // `ACTIVE`, which is the case the row below the wait states.
    for case in ["inside the create's window", "inside the update's window"] {
        let answer = endpoint_request(&router, &arn, &["HTTPS", "WSS"], "MASTER").await;
        let reported = describe_channel(&router, name).await["ChannelStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let refused = answer.status == 400
            && answer.error_code() == "ResourceInUseException"
            && answer.message() == kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE;
        assert!(
            refused || reported == "ACTIVE",
            "case {case:?}: a channel the service left in {reported:?} must be refused HTTP \
             400 ResourceInUseException {:?}, got {} {:?}",
            kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE,
            answer.status,
            answer.body
        );

        // Once the status the clock owed has arrived, the same request is served.
        let version = wait_until_active(&router, name).await;
        let answer = endpoint_request(&router, &arn, &["HTTPS", "WSS"], "MASTER").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an ACTIVE channel must be served, got {} {:?}",
            answer.status, answer.body
        );

        if case == "inside the create's window" {
            // The update is what puts the channel back into a transient status, for the
            // second pass of this loop.
            let answer = call(
                &router,
                "/updateSignalingChannel",
                serde_json::json!({
                    "ChannelARN": arn.clone(),
                    "CurrentVersion": version,
                    "SingleMasterConfiguration": { "MessageTtlSeconds": 90 }
                }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: UpdateSignalingChannel must answer 200, got {} {:?}",
                answer.status, answer.body
            );
        }
    }
}

/// RULE: a WRITE of a stored signaling channel is served in the ONE status a channel
/// record is available to be acted on — `ACTIVE` — so a record the store holds in any
/// other value of the modeled `Status` enum is the modeled `ResourceInUseException`
/// (HTTP 400) carrying this surface's non-active sentence, and nothing of the record
/// moves: not its configuration, not its `Version`, and not the status itself, so the
/// transition the clock still owes that record is the one the next caller reads.
///
/// Stated over EVERY value of `Status` (`kvs::ops::types::STATUS_VALUES`, from
/// `smithy_query(query="shape", shape="Status")`) rather than only over the two a channel
/// of this service passes through on its own, and with the FORM of the write varied per
/// row — each published `MessageTtlSeconds` bound (`@range` 5..120, from
/// `smithy_query(query="shape", shape="SingleMasterConfiguration")`), one value between
/// them, and a request naming no configuration at all — because the gate reads the stored
/// status and nothing of the request. Every row quotes the LIVE `CurrentVersion`, so the
/// status is the only reason a refused row is refused.
#[tokio::test]
async fn an_update_is_served_only_for_a_channel_in_active_status() {
    /// The `MessageTtlSeconds` each row writes, cycled over the statuses below.
    const WRITTEN_TTLS: [Option<i64>; 4] = [Some(5), Some(120), Some(37), None];

    let (engine, router) = harness_with_engine();

    for (index, status) in kvs::ops::types::STATUS_VALUES.iter().enumerate() {
        let ttl = WRITTEN_TTLS[index % WRITTEN_TTLS.len()];
        let case = format!("a channel in {status} written with MessageTtlSeconds {ttl:?}");
        let name = format!("update-status-gate-{index}");
        let arn = create_channel(&router, &name).await;
        // The create is asynchronous, so a row starts from the settled record and then
        // puts it into the status the row is about.
        let live = wait_until_active(&router, &name).await;
        set_channel_status(&engine, &name, status);

        let mut request = serde_json::json!({
            "ChannelARN": arn.clone(),
            "CurrentVersion": live.clone(),
        });
        if let Some(ttl) = ttl {
            request["SingleMasterConfiguration"] = serde_json::json!({ "MessageTtlSeconds": ttl });
        }
        let answer = call(&router, "/updateSignalingChannel", request.clone()).await;

        if *status == kvs::state::STATUS_ACTIVE {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: an ACTIVE channel must be served, got {} {:?}",
                answer.status, answer.body
            );
            // The served write moved the record: the configuration it named, a fresh
            // version, and the non-terminal status the asynchronous update owes `ACTIVE`
            // from.
            let info = describe_channel(&router, &name).await;
            let expected_ttl = ttl.unwrap_or(i64::from(kvs::state::DEFAULT_MESSAGE_TTL_SECONDS));
            assert_eq!(
                info["SingleMasterConfiguration"]["MessageTtlSeconds"],
                serde_json::json!(expected_ttl),
                "case {case:?}: expected the stored TTL to be {expected_ttl}, got {info:?}"
            );
            // The status is read as the PAIR that holds at every instant: the update
            // leaves the channel in the non-terminal status, and the clock owes it
            // `ACTIVE` from there, so a read that lands past that instant is the other
            // half of the same claim rather than a different one.
            let reported = info["ChannelStatus"].as_str().unwrap_or_default().to_string();
            assert!(
                reported == "UPDATING" || reported == kvs::state::STATUS_ACTIVE,
                "case {case:?}: a served update leaves the channel UPDATING until the clock \
                 owes it ACTIVE, got {info:?}"
            );
            assert_ne!(
                info["Version"],
                serde_json::json!(live.clone()),
                "case {case:?}: a served update re-mints the Version, got {info:?}"
            );
            continue;
        }

        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: expected HTTP 400 ResourceInUseException, got {} {:?}",
            answer.status,
            answer.body
        );
        let actual = answer.message();
        assert_eq!(
            actual, CHANNEL_NOT_ACTIVE,
            "case {case:?}: expected Message {CHANNEL_NOT_ACTIVE:?}, got {actual:?}"
        );
        assert_eq!(
            answer.error_type, "ResourceInUseException",
            "case {case:?}: a restJson1 error names its shape in x-amzn-errortype, got {:?}",
            answer.error_type
        );

        // The refusal wrote nothing: the status the next caller reads, the version it has
        // to quote and the configuration the channel carries are the ones it had.
        let info = describe_channel(&router, &name).await;
        assert_eq!(
            (
                info["ChannelStatus"].clone(),
                info["Version"].clone(),
                info["SingleMasterConfiguration"]["MessageTtlSeconds"].clone()
            ),
            (
                serde_json::json!(status),
                serde_json::json!(live.clone()),
                serde_json::json!(kvs::state::DEFAULT_MESSAGE_TTL_SECONDS)
            ),
            "case {case:?}: a refused update must change nothing, got {info:?}"
        );

        // And the gate is on the STATUS alone: the very same write, quoting the very same
        // version, is served once the record is back in the one status it is served in.
        set_channel_status(&engine, &name, kvs::state::STATUS_ACTIVE);
        let answer = call(&router, "/updateSignalingChannel", request).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the same write must be served in ACTIVE, got {} {:?}",
            answer.status, answer.body
        );
    }
}

/// One request body for the channel `arn`, quoting the `version` the store holds for it
/// right now: the rows of the suite below differ by OPERATION, so each row builds its own
/// body from the same record.
type ChannelRequest = fn(&str, &str) -> serde_json::Value;

/// RULE: the ONE status a stored signaling channel is available to be acted on in is read
/// the SAME way by every operation that acts on that channel, so one record in one status
/// cannot be served by one of them and refused by another: a channel the store holds in
/// any status other than `ACTIVE` is the modeled `ResourceInUseException` (HTTP 400) from
/// each of them, carrying that operation's own sentence for the condition, and the very
/// same requests are served by each of them once the record is `ACTIVE`.
///
/// What this suite adds to the per-operation suites above, which state the gate one
/// operation at a time: the answers are collected from EVERY operation of this surface
/// whose handler acts on a channel record and declares that error (the channel mutation
/// guarded by `CurrentVersion`, the endpoint announcement, and the media-storage update)
/// and asserted as ONE list per status, so the property under test is that they AGREE —
/// the property a single operation reading the status its own way breaks while every
/// per-operation suite stays green. Crossed with every value of the modeled `Status` enum
/// (`kvs::ops::types::STATUS_VALUES`, from `smithy_query(query="shape", shape="Status")`).
#[tokio::test]
async fn every_operation_that_acts_on_a_channel_reads_one_status_gate() {
    let (engine, router) = harness_with_engine();
    let channel = "channel-one-status-gate";
    let channel_arn = create_channel(&router, channel).await;
    wait_until_active(&router, channel).await;

    // (the operation's route, the body it sends for this channel, the sentence THAT
    // operation words this condition with). Every body quotes the LIVE version, so the
    // stored status is the only reason a row is refused.
    let operations: Vec<(&str, ChannelRequest, &str)> = vec![
        (
            "/updateSignalingChannel",
            |arn, version| {
                serde_json::json!({
                    "ChannelARN": arn,
                    "CurrentVersion": version,
                    "SingleMasterConfiguration": { "MessageTtlSeconds": 90 }
                })
            },
            kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE,
        ),
        (
            "/getSignalingChannelEndpoint",
            |arn, _version| {
                serde_json::json!({
                    "ChannelARN": arn,
                    "SingleMasterChannelEndpointConfiguration": {
                        "Protocols": ["HTTPS", "WSS"], "Role": "MASTER"
                    }
                })
            },
            kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE,
        ),
        (
            "/updateMediaStorageConfiguration",
            |arn, _version| {
                serde_json::json!({
                    "ChannelARN": arn,
                    "MediaStorageConfiguration": { "Status": "DISABLED" }
                })
            },
            kvs::state::MEDIA_STORAGE_IN_USE_MESSAGE,
        ),
    ];

    for status in kvs::ops::types::STATUS_VALUES {
        // What each operation answered for the one record in this one status: the route,
        // the HTTP status and the wire error code. The assertion is on this WHOLE list at
        // once, because the property is that its entries agree.
        let mut answered: Vec<(&str, u16, String)> = Vec::new();
        for (route, request, sentence) in &operations {
            // Every call sees the record in the status this pass is about; a served call
            // re-mints the version, so each body is built from what the store holds now.
            set_channel_status(&engine, channel, status);
            let version = describe_channel(&router, channel).await["Version"]
                .as_str()
                .unwrap_or_else(|| panic!("case {route} in {status}: ChannelInfo has a Version"))
                .to_string();
            let answer = call(&router, route, request(&channel_arn, &version)).await;
            if *status != kvs::state::STATUS_ACTIVE {
                // The gate is one rule read one way; the SENTENCE stays each operation's
                // own, which is why the agreement is asserted on the code and not on it.
                let actual = answer.message();
                assert_eq!(
                    actual, *sentence,
                    "case {route} on a channel in {status}: expected Message {sentence:?}, got \
                     {actual:?}"
                );
            }
            answered.push((route, answer.status, answer.error_code()));
        }

        // The one answer the status alone decides: the served status serves every one of
        // them, and any other value of the enum refuses every one of them alike.
        let expected: Vec<(&str, u16, String)> = operations
            .iter()
            .map(|(route, _, _)| {
                if *status == kvs::state::STATUS_ACTIVE {
                    (*route, 200, String::new())
                } else {
                    (*route, 400, "ResourceInUseException".to_string())
                }
            })
            .collect();
        assert_eq!(
            answered, expected,
            "case: a channel in {status} must be answered the same way by every operation \
             that acts on it, expected {expected:?}, got {answered:?}"
        );
    }
}

/// The media-storage configuration `DescribeMediaStorageConfiguration` reports for
/// `channel_arn`, as the pair a caller branches on: its `Status`, and the `StreamARN` it
/// names while there is a mapping.
async fn media_storage_configuration(
    router: &MultiServiceRouter,
    channel_arn: &str,
) -> (String, Option<String>) {
    let answer = call(
        router,
        "/describeMediaStorageConfiguration",
        serde_json::json!({ "ChannelARN": channel_arn }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "DescribeMediaStorageConfiguration failed with {:?}",
        answer.body
    );
    let configuration = &answer.body["MediaStorageConfiguration"];
    (
        configuration["Status"].as_str().unwrap_or_default().to_string(),
        configuration["StreamARN"].as_str().map(str::to_string),
    )
}

/// The ARNs `DescribeMappedResourceConfiguration` reports for `stream_arn` — the STREAM
/// side of the one mapping, read back so a refusal that silently dropped it is caught
/// there too.
async fn mapped_resource_arns(router: &MultiServiceRouter, stream_arn: &str) -> Vec<String> {
    let answer = call(
        router,
        "/describeMappedResourceConfiguration",
        serde_json::json!({ "StreamARN": stream_arn }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "DescribeMappedResourceConfiguration failed with {:?}",
        answer.body
    );
    answer.body["MappedResourceConfigurationList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| item["ARN"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: `UpdateMediaStorageConfiguration` is served only while the signaling channel its
/// `ChannelARN` names is in `ACTIVE` status — whichever `Status` the configuration it
/// carries sets — because the channel is as much an input of the condition the modeled
/// `ResourceInUseException` (HTTP 400) is documented for as the stream is ("if the
/// provided input StreamARN or ChannelARN is not in Active status … The DescribeStream or
/// DescribeSignalingChannel API to determine the status of the resource"), and a refused
/// call leaves the mapping both sides report exactly as it was.
///
/// The rows differ along the channel's status (every value of the modeled `Status` enum,
/// so the one served status is shown against each of the others) and the FORM of the
/// call: enabling into a retaining stream, disabling with no `StreamARN`, and disabling
/// while naming one the form does not need. The configuration each row starts from is the
/// enabled mapping, so a disabling row refused in a transient status would be visible as
/// a dropped mapping on the channel side and on the stream side alike.
#[tokio::test]
async fn a_media_storage_update_is_served_only_while_the_channel_is_active() {
    let (engine, router) = harness_with_engine();

    let channel = "media-storage-state-gate";
    let channel_arn = create_channel(&router, channel).await;
    let stream = "media-storage-state-gate-stream";
    let stream_arn = create_stream(&router, stream, 24).await;
    wait_until_stream_active(&router, stream).await;
    wait_until_active(&router, channel).await;

    // (case, the configuration the call carries, the pair the channel reports once a
    // served call has written it)
    let forms: Vec<(&str, serde_json::Value, (&str, bool))> = vec![
        (
            "enable storage into a retaining stream",
            serde_json::json!({ "Status": "ENABLED", "StreamARN": stream_arn.clone() }),
            ("ENABLED", true),
        ),
        (
            "disable storage, naming no stream",
            serde_json::json!({ "Status": "DISABLED" }),
            ("DISABLED", false),
        ),
        (
            "disable storage, naming a stream the disabling form does not need",
            serde_json::json!({ "Status": "DISABLED", "StreamARN": stream_arn.clone() }),
            ("DISABLED", false),
        ),
    ];

    for status in kvs::ops::types::STATUS_VALUES {
        for (case, configuration, (expected_status, expected_mapped)) in &forms {
            // Every row starts from the same place: an ACTIVE channel whose media is
            // stored in the stream, which is the state a dropped mapping would show in.
            set_channel_status(&engine, channel, "ACTIVE");
            let answer = call(
                &router,
                "/updateMediaStorageConfiguration",
                serde_json::json!({
                    "ChannelARN": channel_arn.clone(),
                    "MediaStorageConfiguration": {
                        "Status": "ENABLED", "StreamARN": stream_arn.clone()
                    }
                }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} on a channel in {status}: the mapping the row starts from \
                 must be written, got {} {:?}",
                answer.status, answer.body
            );

            set_channel_status(&engine, channel, status);
            let before = media_storage_configuration(&router, &channel_arn).await;
            let answer = call(
                &router,
                "/updateMediaStorageConfiguration",
                serde_json::json!({
                    "ChannelARN": channel_arn.clone(),
                    "MediaStorageConfiguration": configuration.clone()
                }),
            )
            .await;

            if *status == "ACTIVE" {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} on a channel in {status}: expected HTTP 200, got {} {:?}",
                    answer.status, answer.body
                );
                let after = media_storage_configuration(&router, &channel_arn).await;
                let expected = (
                    (*expected_status).to_string(),
                    expected_mapped.then(|| stream_arn.clone()),
                );
                assert_eq!(
                    after, expected,
                    "case {case:?} on a channel in {status}: expected the configuration \
                     {expected:?} to read back, got {after:?}"
                );
                let mapped = mapped_resource_arns(&router, &stream_arn).await;
                let expected_arns: Vec<String> = expected_mapped
                    .then(|| vec![channel_arn.clone()])
                    .unwrap_or_default();
                assert_eq!(
                    mapped, expected_arns,
                    "case {case:?} on a channel in {status}: expected the stream side to \
                     report {expected_arns:?}, got {mapped:?}"
                );
            } else {
                assert_eq!(
                    (answer.status, answer.error_code().as_str()),
                    (400, "ResourceInUseException"),
                    "case {case:?} on a channel in {status}: expected HTTP 400 \
                     ResourceInUseException, got {} {:?}",
                    answer.status,
                    answer.body
                );
                let actual = answer.message();
                assert_eq!(
                    actual,
                    kvs::state::MEDIA_STORAGE_IN_USE_MESSAGE,
                    "case {case:?} on a channel in {status}: expected Message {:?}, got \
                     {actual:?}",
                    kvs::state::MEDIA_STORAGE_IN_USE_MESSAGE
                );
                assert_eq!(
                    answer.error_type, "ResourceInUseException",
                    "case {case:?} on a channel in {status}: a restJson1 error names its \
                     shape in x-amzn-errortype, got {:?}",
                    answer.error_type
                );

                // The refusal wrote nothing: both sides of the mapping still report the
                // one the row started from.
                let after = media_storage_configuration(&router, &channel_arn).await;
                assert_eq!(
                    after, before,
                    "case {case:?} on a channel in {status}: a refused update must change \
                     nothing, expected {before:?}, got {after:?}"
                );
                let mapped = mapped_resource_arns(&router, &stream_arn).await;
                assert_eq!(
                    mapped,
                    vec![channel_arn.clone()],
                    "case {case:?} on a channel in {status}: a refused update must keep the \
                     stream's mapping, got {mapped:?}"
                );
            }

            // The update writes the configuration, never the channel's own status, so the
            // status a row set is the status the next caller reads.
            let info = describe_channel(&router, channel).await;
            assert_eq!(
                info["ChannelStatus"], *status,
                "case {case:?} on a channel in {status}: the stored status must be left \
                 alone, got {info:?}"
            );
        }
    }
}

/// The page a `ListSignalingChannels` request naming no `MaxResults` is bounded by: "The
/// maximum number of channels to return in the response. The default is 500"
/// (`ListSignalingChannelsInput$MaxResults`, read with
/// `smithy_query(query="doc", shape="ListSignalingChannelsInput", member="MaxResults")`).
const CHANNEL_PAGE_DEFAULT: usize = 500;

/// The same bound for the SIBLING listing, which targets the very same
/// `ListStreamsInputLimit` range shape and documents a different default: "The maximum
/// number of streams to return in the response. The default is 10,000"
/// (`ListStreamsInput$MaxResults`). Two listings sharing one `@range` shape default
/// differently, which is why the shape's maximum cannot be the source of either.
const STREAM_PAGE_DEFAULT: usize = 10_000;

/// The name of the resource at `index` of a generated index, zero padded so the names
/// sort in the order they were generated. Both `ChannelName` and `StreamName` model the
/// pattern `^[a-zA-Z0-9_.-]+$`, which admits it, so the boundary validator passes the
/// create through to the rule under test.
fn generated_resource_name(index: usize) -> String {
    format!("page-probe-{index:05}")
}

/// The `ChannelName` of every entry of a `ChannelInfoList`, in the order the listing
/// returned them.
fn listed_channel_names(answer: &Answer) -> Vec<String> {
    listed_member(answer, "ChannelInfoList", "ChannelName")
}

/// The `StreamName` of every entry of a `StreamInfoList`, in the order the listing
/// returned them.
fn listed_stream_names(answer: &Answer) -> Vec<String> {
    listed_member(answer, "StreamInfoList", "StreamName")
}

/// One string `member` of every entry of the `list` member of a listing's body.
fn listed_member(answer: &Answer, list: &str, member: &str) -> Vec<String> {
    answer
        .body
        .get(list)
        .and_then(serde_json::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .get(member)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The resume token of a listing answer, `None` on a last page — which reaches the wire
/// as JSON `null` rather than as a missing key.
fn resume_token(answer: &Answer) -> Option<String> {
    answer
        .body
        .get("NextToken")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

/// RULE: a listing bounds a request that names no `MaxResults` by the default documented
/// on THAT operation's own `MaxResults` member — not by the maximum of the `@range` shape
/// the member targets — and mints a resume token whenever that bound truncates the stored
/// index.
///
/// The rows differ along the page bound the request carries: none at all, the modeled
/// start-of-chain empty token, a bound below the documented default, one exactly at it,
/// and one above it (where the caller's bound is what applies).
#[tokio::test]
async fn an_unbounded_channel_listing_pages_at_the_default_its_member_documents() {
    let router = harness();
    // One channel past the documented default, so the default has something to truncate.
    let held = CHANNEL_PAGE_DEFAULT + 1;
    for index in 0..held {
        create_channel(&router, &generated_resource_name(index)).await;
    }

    // (case, request body, how many entries the page must hold, whether a token follows)
    let rows: Vec<(&str, serde_json::Value, usize, bool)> = vec![
        (
            "no MaxResults at all",
            serde_json::json!({}),
            CHANNEL_PAGE_DEFAULT,
            true,
        ),
        (
            "an empty NextToken, the modeled start of the chain",
            serde_json::json!({ "NextToken": "" }),
            CHANNEL_PAGE_DEFAULT,
            true,
        ),
        (
            "a MaxResults below the documented default",
            serde_json::json!({ "MaxResults": 7 }),
            7,
            true,
        ),
        (
            "a MaxResults exactly at the documented default",
            serde_json::json!({ "MaxResults": CHANNEL_PAGE_DEFAULT }),
            CHANNEL_PAGE_DEFAULT,
            true,
        ),
        (
            "a MaxResults above the documented default, which the caller's bound wins",
            serde_json::json!({ "MaxResults": held }),
            held,
            false,
        ),
    ];

    for (case, body, expected_len, expects_token) in rows {
        let answer = call(&router, "/listSignalingChannels", body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let names = listed_channel_names(&answer);
        let expected: Vec<String> = (0..expected_len).map(generated_resource_name).collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected the first {expected_len} channels of {held} in name \
             order, got {} entries: {names:?}",
            names.len()
        );
        let token = resume_token(&answer);
        assert_eq!(
            token.is_some(),
            expects_token,
            "case {case:?}: expected a NextToken? {expects_token}, got {token:?}"
        );
    }

    // The default's token resumes where its page stopped, so the chain still covers the
    // whole index exactly once.
    let first = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
    let token = resume_token(&first).unwrap_or_else(|| {
        panic!(
            "case \"the default's token chain\": the truncated page must carry a NextToken, \
             got {:?}",
            first.body
        )
    });
    let second = call(
        &router,
        "/listSignalingChannels",
        serde_json::json!({ "NextToken": token }),
    )
    .await;
    let mut walked = listed_channel_names(&first);
    walked.extend(listed_channel_names(&second));
    let whole: Vec<String> = (0..held).map(generated_resource_name).collect();
    assert_eq!(
        walked, whole,
        "case \"the default's token chain\": the pages must concatenate to the whole index \
         of {held}, got {} entries",
        walked.len()
    );
    let tail = resume_token(&second);
    assert_eq!(
        tail, None,
        "case \"the default's token chain\": the page that exhausts the index carries no \
         NextToken, got {tail:?}"
    );
}

/// RULE (the boundary of the same rule): an index exactly at the documented default is
/// one COMPLETE page, so nothing is truncated and no resume token is minted.
#[tokio::test]
async fn a_channel_index_exactly_at_the_documented_default_is_one_complete_page() {
    let router = harness();
    for index in 0..CHANNEL_PAGE_DEFAULT {
        create_channel(&router, &generated_resource_name(index)).await;
    }

    let answer = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
    assert_eq!(
        answer.status, 200,
        "case \"an index exactly at the default\": expected HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    let names = listed_channel_names(&answer);
    let whole: Vec<String> = (0..CHANNEL_PAGE_DEFAULT)
        .map(generated_resource_name)
        .collect();
    assert_eq!(
        names, whole,
        "case \"an index exactly at the default\": expected all {CHANNEL_PAGE_DEFAULT} \
         channels in name order, got {} entries",
        names.len()
    );
    let token = resume_token(&answer);
    assert_eq!(
        token, None,
        "case \"an index exactly at the default\": a complete page carries no NextToken, \
         got {token:?}"
    );
}

/// RULE, read on the SIBLING listing that shares the `ListStreamsInputLimit` range shape
/// and documents a LARGER default: an index the channel listing's default would truncate
/// comes back whole here, and only a `MaxResults` the caller names truncates it.
#[tokio::test]
async fn an_unbounded_stream_listing_pages_at_its_own_documented_default() {
    let router = harness();
    // One past the SIBLING listing's documented default and far below this listing's, so
    // the index distinguishes the two defaults.
    let held = CHANNEL_PAGE_DEFAULT + 1;
    assert!(
        held < STREAM_PAGE_DEFAULT,
        "case \"the probe index\": {held} streams must sit below this listing's documented \
         default of {STREAM_PAGE_DEFAULT}"
    );
    for index in 0..held {
        create_stream(&router, &generated_resource_name(index), 0).await;
    }

    let answer = call(&router, "/listStreams", serde_json::json!({})).await;
    assert_eq!(
        answer.status, 200,
        "case \"no MaxResults at all\": expected HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    let names = listed_stream_names(&answer);
    let whole: Vec<String> = (0..held).map(generated_resource_name).collect();
    assert_eq!(
        names, whole,
        "case \"no MaxResults at all\": expected all {held} streams in name order, got {} \
         entries",
        names.len()
    );
    let token = resume_token(&answer);
    assert_eq!(
        token, None,
        "case \"no MaxResults at all\": an index below the documented default is one \
         complete page, got {token:?}"
    );

    // The bound the caller names still truncates, so the larger default is the default
    // and not an absence of paging.
    let bounded = call(
        &router,
        "/listStreams",
        serde_json::json!({ "MaxResults": CHANNEL_PAGE_DEFAULT }),
    )
    .await;
    assert_eq!(
        bounded.status, 200,
        "case \"an explicit MaxResults\": expected HTTP 200, got {} with {:?}",
        bounded.status, bounded.body
    );
    let bounded_names = listed_stream_names(&bounded);
    assert_eq!(
        bounded_names.len(),
        CHANNEL_PAGE_DEFAULT,
        "case \"an explicit MaxResults\": expected {CHANNEL_PAGE_DEFAULT} streams, got {} \
         entries",
        bounded_names.len()
    );
    let bounded_token = resume_token(&bounded);
    assert!(
        bounded_token.is_some(),
        "case \"an explicit MaxResults\": a truncated page must carry a NextToken, got {:?}",
        bounded.body
    );
}

/// What a row of [`an_accepted_channel_delete_is_owed_by_the_clock`] drives the one rule
/// with: the channel it addresses and what the accepted delete said about its version.
struct DeleteCase {
    /// What an assertion names this row by.
    case: &'static str,
    /// The channel the row creates and deletes.
    name: &'static str,
    /// Whether the row waits for the asynchronous create to settle before deleting, so the
    /// rule is read both from the terminal status and from the create's transient one.
    settle_create_first: bool,
    /// Whether the accepted delete quotes the stored `CurrentVersion` or names none ("if
    /// you don't specify the channel's current version, the most recent version is
    /// deleted").
    quote_version: bool,
}

/// RULE: `DeleteSignalingChannel` is an asynchronous operation, so an accepted delete
/// MARKS the channel — the record stays, in the non-terminal `DELETING` status the modeled
/// `Status` enum carries, with its `Version` as it was — and its removal from the store is
/// owed by the clock rather than performed inside the call. A caller that polls the read
/// while the removal is owed therefore sees the deleting state, a repeated delete of a
/// channel already being deleted is the modeled `ResourceInUseException` (HTTP 400) for a
/// resource that is "not in Active status" rather than a missing resource, the name and the
/// ARN stay taken until the removal falls due, and only then does every reader state the
/// channel's absence.
///
/// The rows differ along what the rule generalises over: whether the delete arrives on a
/// settled channel or on one whose asynchronous create the clock still owes, and whether it
/// quotes the stored version or names none. Every row is driven to the mark first and
/// polled for its removal afterwards, so each row waits on its own CONDITION rather than on
/// a stretch of the clock.
#[tokio::test]
async fn an_accepted_channel_delete_is_owed_by_the_clock() {
    let router = harness();

    let rows = [
        DeleteCase {
            case: "a settled channel deleted with the stored version",
            name: "owed-settled-guarded",
            settle_create_first: true,
            quote_version: true,
        },
        DeleteCase {
            case: "a settled channel deleted with no version named",
            name: "owed-settled-unguarded",
            settle_create_first: true,
            quote_version: false,
        },
        DeleteCase {
            case: "a channel deleted while its create is still owed",
            name: "owed-creating-guarded",
            settle_create_first: false,
            quote_version: true,
        },
        DeleteCase {
            case: "a channel deleted with no version while its create is still owed",
            name: "owed-creating-unguarded",
            settle_create_first: false,
            quote_version: false,
        },
    ];

    // The ARN each row's channel was created under, so the row can prove the ARN index
    // outlives the mark and is given up with the record.
    let mut addressed: Vec<String> = Vec::new();

    for row in &rows {
        let DeleteCase {
            case,
            name,
            settle_create_first,
            quote_version,
        } = row;
        let arn = create_channel(&router, name).await;
        if *settle_create_first {
            wait_until_active(&router, name).await;
        }
        let before = describe_channel(&router, name).await;
        let version = before["Version"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: ChannelInfo carries a Version: {before:?}"))
            .to_string();

        let mut request = serde_json::json!({ "ChannelARN": arn.clone() });
        if *quote_version {
            request["CurrentVersion"] = serde_json::json!(version.clone());
        }
        let answer = call(&router, "/deleteSignalingChannel", request.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the delete must be accepted, got {} with {:?}",
            answer.status, answer.body
        );

        // The record is still there, in the status the asynchronous delete leaves it in,
        // and it is the channel that was deleted rather than a re-identified one.
        let marked = describe_channel(&router, name).await;
        assert_eq!(
            marked["ChannelStatus"],
            serde_json::json!("DELETING"),
            "case {case:?}: a channel read straight after its delete is DELETING, got \
             {marked:?}"
        );
        assert_eq!(
            (marked["Version"].clone(), marked["ChannelARN"].clone()),
            (
                serde_json::json!(version.clone()),
                serde_json::json!(arn.clone())
            ),
            "case {case:?}: the mark must leave the Version and the ARN as they were, got \
             {marked:?}"
        );

        // The listing reports the marked record too, so the two readers agree on what the
        // store holds while the removal is owed.
        let listing = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
        let listed = listed_channel_names(&listing);
        assert!(
            listed.contains(&(*name).to_string()),
            "case {case:?}: a channel whose removal is owed is still listed, got {listed:?}"
        );

        // The repeat a client sends when it lost the first answer is the deletion already
        // under way — the status the modeled error names — and not a missing resource.
        let repeated = call(&router, "/deleteSignalingChannel", request).await;
        assert_eq!(
            (repeated.status, repeated.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: a repeated delete is the deletion under way, got {} {:?}",
            repeated.status,
            repeated.body
        );
        let message = repeated.message();
        assert_eq!(
            message,
            kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE,
            "case {case:?}: expected Message {:?}, got {message:?}",
            kvs::state::CHANNEL_NOT_ACTIVE_MESSAGE
        );

        // The status the mark put the record in carries the refusals every other status
        // but `ACTIVE` does, read here through the endpoint announcement.
        let endpoint = endpoint_request(&router, &arn, &["HTTPS"], "MASTER").await;
        assert_eq!(
            (endpoint.status, endpoint.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: no endpoint is announced for a channel being deleted, got {} {:?}",
            endpoint.status,
            endpoint.body
        );

        // The name is this account and region's identifier for the record, which is still
        // held, so a create under it is the conflict a create under a stored name is.
        let duplicate = call(
            &router,
            "/createSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        assert_eq!(
            (duplicate.status, duplicate.error_code().as_str()),
            (400, "ResourceInUseException"),
            "case {case:?}: the name stays taken until the removal falls due, got {} {:?}",
            duplicate.status,
            duplicate.body
        );

        addressed.push(arn);
    }

    // Every row's removal was owed from its own accepted delete, so each is polled for its
    // own condition — the read stating the channel's absence.
    for (row, arn) in rows.iter().zip(&addressed) {
        let DeleteCase { case, name, .. } = row;
        wait_until_channel_gone(&router, name).await;

        let gone = call(
            &router,
            "/describeSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        assert_eq!(
            (gone.status, gone.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a removed channel reads back as absent, got {} {:?}",
            gone.status,
            gone.body
        );

        let listing = call(&router, "/listSignalingChannels", serde_json::json!({})).await;
        let listed = listed_channel_names(&listing);
        assert!(
            !listed.contains(&(*name).to_string()),
            "case {case:?}: a removed channel is no longer listed, got {listed:?}"
        );

        // The ARN went with the record: the delete that resolved through it before now
        // resolves to nothing, which is the one case 404 is reserved for.
        let absent = call(
            &router,
            "/deleteSignalingChannel",
            serde_json::json!({ "ChannelARN": arn }),
        )
        .await;
        assert_eq!(
            (absent.status, absent.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: the removed channel's ARN resolves to nothing, got {} {:?}",
            absent.status,
            absent.body
        );

        // And the name it held is free again.
        let recreated = call(
            &router,
            "/createSignalingChannel",
            serde_json::json!({ "ChannelName": name }),
        )
        .await;
        assert_eq!(
            recreated.status, 200,
            "case {case:?}: the name is free once the removal falls due, got {} with {:?}",
            recreated.status, recreated.body
        );
    }
}
