// SPDX-License-Identifier: CC0-1.0

//! A storage session belongs to a channel whose media is MAPPED to a Kinesis video
//! stream, and a join of a channel without that mapping is refused.
//!
//! The rule these cases assert, one level above the recorded ones (one channel unlinked
//! after a join, one channel never linked, one deleted channel's ARN):
//!
//! > These two operations are the WebRTC *storage* plane: a join records the negotiated
//! > media into the Kinesis video stream the signaling channel is mapped to by
//! > `kinesisvideo:UpdateMediaStorageConfiguration`, so EITHER join of a channel whose
//! > media-storage configuration is not `ENABLED` with a stream — never linked, or linked
//! > and since disabled — is refused HTTP 400 `InvalidArgumentException` with
//! > `No mapping found for the ChannelARN: <the request's channelArn>`, mapping the
//! > channel again makes the very same join succeed, and a `channelArn` that names no
//! > live channel at all is refused HTTP 404 `ResourceNotFoundException` with the fixed,
//! > value-free sentence `The requested channel is not found or not active.`
//!
//! Every case drives the mapping through the operations that OWN it — the control plane's
//! `CreateStream`, `CreateSignalingChannel`, `UpdateMediaStorageConfiguration` and
//! `DescribeMediaStorageConfiguration` — so a join is served, or refused, from the state
//! those calls left behind, with both services mounted on one engine as the router mounts
//! them.
//!
//! The rows differ along the Region, the channel name's spelling, the stream's retention,
//! which participant joins, and how the channel came to have no mapping.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use service_com_amazonaws_kinesisvideowebrtcstorage_awsacuityroutingservicelambda as webrtc_storage;
use smithy_server_runtime::MultiServiceRouter;
use webrtc_storage::state::ComAmazonawsKinesisvideowebrtcstorageAwsacuityroutingservicelambdaState as StorageState;

/// The emulator's own published long-term access key, which every call here presents.
const ACCOUNT_KEY: &str = "AKIDEXAMPLE";

/// How long a case keeps looking for a resource to report `ACTIVE` before failing.
/// Generous for a loaded machine, and bounded so a case that will never settle fails
/// instead of hanging the suite.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a case waits between looks; the CONDITION is what it waits for.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The sentence AWS answers a join whose `channelArn` names no live signaling channel:
/// entirely fixed text, interpolating nothing from the request or from state.
const CHANNEL_NOT_FOUND: &str = "The requested channel is not found or not active.";

/// One answer from the router: the HTTP status and the parsed body, with the error code
/// the envelope names folded in so one accessor reads it either way.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code of a failure, with any Smithy namespace stripped.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit(['#', '/'])
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The text of a failure, under either spelling of the modelled member.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn ok(&self) -> bool {
        self.status == 200 && self.error_code().is_empty()
    }
}

/// The emulator under test: the Kinesis Video control plane and this service's WebRTC
/// storage plane on ONE engine, reached over HTTP.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the core's business: each call below carries a
        // credential SCOPE, which is what names the Region and the caller, without a
        // computed signature.
        router.set_request_authentication(false);
        router.register_service(kvs::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(webrtc_storage::EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    async fn post(&self, region: &str, path: &str, body: &Value) -> Answer {
        let authority = format!("kinesisvideo.{region}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{authority}{path}"))
            .header("host", authority)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential={ACCOUNT_KEY}/20260101/{region}/kinesisvideo/aws4_request, \
                     SignedHeaders=host, Signature=not-verified"
                ),
            )
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let mut body: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        if let (Some(error_type), Some(object)) = (error_type, body.as_object_mut()) {
            object
                .entry("__type".to_string())
                .or_insert(Value::String(error_type));
        }
        Answer { status, body }
    }

    /// Create a stream with `retention` hours of data retention — "in order for WebRTC
    /// Ingestion to work, the stream must have data retention enabled" — and answer its
    /// `StreamARN`.
    async fn create_stream(&self, case: &str, region: &str, name: &str, retention: i32) -> String {
        let created = self
            .post(
                region,
                "/createStream",
                &json!({ "StreamName": name, "DataRetentionInHours": retention }),
            )
            .await;
        assert!(
            created.ok(),
            "case {case:?}: CreateStream must answer 200, got {created:?}"
        );
        created.body["StreamARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {created:?}"))
            .to_string()
    }

    /// Create a `SINGLE_MASTER` signaling channel and answer its `ChannelARN`.
    async fn create_channel(&self, case: &str, region: &str, name: &str) -> String {
        let created = self
            .post(
                region,
                "/createSignalingChannel",
                &json!({ "ChannelName": name, "ChannelType": "SINGLE_MASTER" }),
            )
            .await;
        assert!(
            created.ok(),
            "case {case:?}: CreateSignalingChannel must answer 200, got {created:?}"
        );
        created.body["ChannelARN"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no ChannelARN in {created:?}"))
            .to_string()
    }

    /// Poll a reader until the resource it reads reports `ACTIVE`, as a client waiting on
    /// an asynchronous create does: the CONDITION is what is waited for, under a deadline
    /// far longer than the transition needs.
    async fn await_active(
        &self,
        case: &str,
        region: &str,
        path: &str,
        body: &Value,
        status_at: &[&str],
    ) {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        let mut last = Value::Null;
        while Instant::now() < deadline {
            let answer = self.post(region, path, body).await;
            let mut reported = &answer.body;
            for member in status_at {
                reported = &reported[*member];
            }
            last = reported.clone();
            if last == kvs::state::STATUS_ACTIVE {
                return;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        panic!("case {case:?}: {path} must report ACTIVE before the deadline, got {last:?}");
    }

    /// A stream and a channel of their own, both `ACTIVE` and NOT yet linked to each
    /// other. Answers the channel's and the stream's ARNs.
    async fn ready_pair(
        &self,
        case: &str,
        region: &str,
        name: &str,
        retention: i32,
    ) -> (String, String) {
        let stream_name = format!("{name}-stream");
        let stream_arn = self
            .create_stream(case, region, &stream_name, retention)
            .await;
        let channel_arn = self.create_channel(case, region, name).await;
        self.await_active(
            case,
            region,
            "/describeStream",
            &json!({ "StreamName": stream_name }),
            &["StreamInfo", "Status"],
        )
        .await;
        self.await_active(
            case,
            region,
            "/describeSignalingChannel",
            &json!({ "ChannelARN": channel_arn }),
            &["ChannelInfo", "ChannelStatus"],
        )
        .await;
        (channel_arn, stream_arn)
    }

    /// Set the channel's media-storage configuration, naming `stream_arn` when the call
    /// enables it.
    async fn update_media_storage(
        &self,
        region: &str,
        channel_arn: &str,
        stream_arn: Option<&str>,
        status: &str,
    ) -> Answer {
        let mut configuration = json!({ "Status": status });
        if let (Some(object), Some(stream_arn)) = (configuration.as_object_mut(), stream_arn) {
            object.insert("StreamARN".to_string(), json!(stream_arn));
        }
        self.post(
            region,
            "/updateMediaStorageConfiguration",
            &json!({ "ChannelARN": channel_arn, "MediaStorageConfiguration": configuration }),
        )
        .await
    }

    /// Link the channel to the stream, asserting the control plane took it.
    async fn link(&self, case: &str, region: &str, channel_arn: &str, stream_arn: &str) {
        let linked = self
            .update_media_storage(region, channel_arn, Some(stream_arn), "ENABLED")
            .await;
        assert!(
            linked.ok(),
            "case {case:?}: UpdateMediaStorageConfiguration(ENABLED) must answer 200, got \
             {linked:?}"
        );
    }

    /// Unlink the channel, asserting the control plane took it.
    async fn unlink(&self, case: &str, region: &str, channel_arn: &str) {
        let unlinked = self
            .update_media_storage(region, channel_arn, None, "DISABLED")
            .await;
        assert!(
            unlinked.ok(),
            "case {case:?}: UpdateMediaStorageConfiguration(DISABLED) must answer 200, got \
             {unlinked:?}"
        );
    }

    /// The channel's media-storage configuration, as `DescribeMediaStorageConfiguration`
    /// reports it.
    async fn media_storage_configuration(&self, case: &str, region: &str, channel_arn: &str) -> Value {
        let described = self
            .post(
                region,
                "/describeMediaStorageConfiguration",
                &json!({ "ChannelARN": channel_arn }),
            )
            .await;
        assert!(
            described.ok(),
            "case {case:?}: DescribeMediaStorageConfiguration must answer 200, got {described:?}"
        );
        described.body["MediaStorageConfiguration"].clone()
    }

    async fn join_as_producer(&self, region: &str, channel_arn: &str) -> Answer {
        self.post(
            region,
            "/joinStorageSession",
            &json!({ "channelArn": channel_arn }),
        )
        .await
    }

    async fn join_as_viewer(&self, region: &str, channel_arn: &str, client_id: &str) -> Answer {
        self.post(
            region,
            "/joinStorageSessionAsViewer",
            &json!({ "channelArn": channel_arn, "clientId": client_id }),
        )
        .await
    }

    /// How many joins the channel's storage session has served, of either kind — the only
    /// thing an empty-bodied join leaves behind, read from the store that holds it. `0`
    /// for a channel with no session at all.
    fn joins_served(&self, channel_arn: &str) -> u64 {
        let state = self.engine.state::<StorageState>();
        let store = state.lock();
        store.session(channel_arn).map_or(0, |session| {
            session.join_count
                + session
                    .viewers
                    .values()
                    .map(|viewer| viewer.join_count)
                    .sum::<u64>()
        })
    }

    fn has_session(&self, channel_arn: &str) -> bool {
        let state = self.engine.state::<StorageState>();
        let store = state.lock();
        store.session(channel_arn).is_some()
    }
}

/// Which participant a row joins as: the video producing device, or a viewer under its
/// own `clientId`.
#[derive(Debug, Clone, Copy)]
enum Participant {
    Producer,
    Viewer(&'static str),
}

/// One row: the channel to create, the stream to link it to, and who joins.
struct Row {
    case: &'static str,
    region: &'static str,
    channel_name: &'static str,
    /// The stream's `DataRetentionInHours`; any positive value admits ingestion.
    retention: i32,
    participant: Participant,
}

/// The rows differ along the Region, the channel name's spelling, the stream's retention
/// and which participant joins.
const ROWS: &[Row] = &[
    Row {
        case: "the recorded producer case",
        region: "us-west-2",
        channel_name: "sim2real-kvnf-ch",
        retention: 1,
        participant: Participant::Producer,
    },
    Row {
        case: "the recorded viewer case, in another Region",
        region: "eu-central-1",
        channel_name: "edge.cam_01-A",
        retention: 24,
        participant: Participant::Viewer("viewer-1"),
    },
    Row {
        case: "a one-letter name and a longer retention",
        region: "ap-northeast-1",
        channel_name: "m",
        retention: 720,
        participant: Participant::Viewer("c.1-A_x"),
    },
    Row {
        case: "a mixed-case dotted name, a fourth Region",
        region: "us-east-1",
        channel_name: "Cam.2_B-9",
        retention: 2,
        participant: Participant::Producer,
    },
];

impl Emulator {
    /// The row's join, run against `channel_arn`.
    async fn join(&self, row: &Row, channel_arn: &str) -> Answer {
        match row.participant {
            Participant::Producer => self.join_as_producer(row.region, channel_arn).await,
            Participant::Viewer(client_id) => {
                self.join_as_viewer(row.region, channel_arn, client_id)
                    .await
            }
        }
    }
}

/// A join needs the channel's media-storage configuration `ENABLED` with a stream: it is
/// refused without one, served with one, refused again once it is disabled, and served
/// again once it is re-enabled — and every refusal leaves the configuration and the
/// session exactly as they were.
#[tokio::test]
async fn a_join_needs_the_channels_media_storage_mapping() {
    let emulator = Emulator::new();

    for row in ROWS {
        let case = row.case;
        let (channel_arn, stream_arn) = emulator
            .ready_pair(case, row.region, row.channel_name, row.retention)
            .await;
        let no_mapping = format!("No mapping found for the ChannelARN: {channel_arn}");

        // 1 — never linked: nothing records the channel's media, so there is no storage
        // session to join.
        let refused = emulator.join(row, &channel_arn).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code().as_str(),
                refused.message().as_str()
            ),
            (400, "InvalidArgumentException", no_mapping.as_str()),
            "case {case:?}: a join of a never-linked channel must be refused, got {refused:?}"
        );
        assert!(
            !emulator.has_session(&channel_arn),
            "case {case:?}: a refused join must record no session"
        );
        assert_eq!(
            emulator
                .media_storage_configuration(case, row.region, &channel_arn)
                .await,
            json!({ "Status": "DISABLED" }),
            "case {case:?}: a refused join must leave the configuration untouched"
        );

        // 2 — linked: the very same join is served.
        emulator
            .link(case, row.region, &channel_arn, &stream_arn)
            .await;
        let served = emulator.join(row, &channel_arn).await;
        assert!(
            served.ok(),
            "case {case:?}: a join of a linked channel must answer 200, got {served:?}"
        );
        assert_eq!(
            emulator.joins_served(&channel_arn),
            1,
            "case {case:?}: the served join must be the session's first"
        );

        // 3 — unlinked again: the same refusal, with the same sentence, and the session
        // the served join left is not disturbed.
        emulator.unlink(case, row.region, &channel_arn).await;
        let refused_again = emulator.join(row, &channel_arn).await;
        assert_eq!(
            (
                refused_again.status,
                refused_again.error_code().as_str(),
                refused_again.message().as_str()
            ),
            (400, "InvalidArgumentException", no_mapping.as_str()),
            "case {case:?}: a join of an unlinked channel must be refused, got {refused_again:?}"
        );
        assert_eq!(
            emulator.joins_served(&channel_arn),
            1,
            "case {case:?}: a refused join must serve none, got {}",
            emulator.joins_served(&channel_arn)
        );
        assert_eq!(
            emulator
                .media_storage_configuration(case, row.region, &channel_arn)
                .await,
            json!({ "Status": "DISABLED" }),
            "case {case:?}: the refusal must leave the configuration DISABLED"
        );

        // 4 — linked once more: the same join is served again.
        emulator
            .link(case, row.region, &channel_arn, &stream_arn)
            .await;
        let served_again = emulator.join(row, &channel_arn).await;
        assert!(
            served_again.ok(),
            "case {case:?}: re-linking must make the same join succeed, got {served_again:?}"
        );
        assert_eq!(
            emulator.joins_served(&channel_arn),
            2,
            "case {case:?}: the session must have served both joins"
        );
    }
}

/// One channel's refusal is its own: a channel without a mapping is refused while its
/// neighbour, linked to a stream of its own, goes on serving joins.
#[tokio::test]
async fn an_unmapped_channels_refusal_leaves_its_neighbour_serving() {
    let region = "us-west-2";
    let emulator = Emulator::new();
    let case = "two channels, one linked";
    let (linked_arn, stream_arn) = emulator.ready_pair(case, region, "linked", 1).await;
    let (unlinked_arn, _spare_stream) = emulator.ready_pair(case, region, "unlinked", 1).await;
    emulator.link(case, region, &linked_arn, &stream_arn).await;

    for round in 1..=2u64 {
        let refused = emulator.join_as_producer(region, &unlinked_arn).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, "InvalidArgumentException"),
            "case {case:?} round {round}: the unlinked channel must be refused, got {refused:?}"
        );
        let served = emulator
            .join_as_viewer(region, &linked_arn, "viewer-1")
            .await;
        assert!(
            served.ok(),
            "case {case:?} round {round}: the linked channel must go on serving, got {served:?}"
        );
        assert_eq!(
            emulator.joins_served(&linked_arn),
            round,
            "case {case:?} round {round}: the linked channel's session counts its own joins only"
        );
        assert!(
            !emulator.has_session(&unlinked_arn),
            "case {case:?} round {round}: the refused channel must hold no session"
        );
    }
}

/// A `channelArn` that names no live channel is refused with the FIXED not-found
/// sentence, which carries nothing of the request or of the store, and the live channel
/// stays joinable through the refusals.
#[tokio::test]
async fn a_join_of_an_arn_no_live_channel_carries_reports_the_fixed_sentence() {
    let region = "us-west-2";
    let emulator = Emulator::new();
    let case = "a live channel beside a deleted one";

    let (live_arn, live_stream) = emulator.ready_pair(case, region, "still-here", 1).await;
    emulator.link(case, region, &live_arn, &live_stream).await;
    let (gone_arn, gone_stream) = emulator.ready_pair(case, region, "kvnf-dead", 1).await;
    emulator.link(case, region, &gone_arn, &gone_stream).await;

    // The positive control: the live channel serves a join.
    let served = emulator.join_as_producer(region, &live_arn).await;
    assert!(
        served.ok(),
        "case {case:?}: the live channel must serve a join, got {served:?}"
    );

    // The second channel is released from its stream and deleted, so its ARN names no
    // channel this emulator holds.
    emulator.unlink(case, region, &gone_arn).await;
    let deleted = emulator
        .post(
            region,
            "/deleteSignalingChannel",
            &json!({ "ChannelARN": gone_arn }),
        )
        .await;
    assert!(
        deleted.ok(),
        "case {case:?}: DeleteSignalingChannel must answer 200, got {deleted:?}"
    );

    // (case, channelArn): a deleted channel's ARN, the live channel's ARN with its
    // creation suffix moved on by one, and an ARN of another account and Region that no
    // create ever minted. Each is a syntactically valid channel ARN naming no channel.
    let resuffixed = resuffixed(&live_arn);
    let rows: &[(&str, &str)] = &[
        ("the deleted channel's own ARN", gone_arn.as_str()),
        ("the live channel's ARN, one creation suffix on", resuffixed.as_str()),
        (
            "an ARN no create ever minted",
            "arn:aws:kinesisvideo:eu-west-2:111122223333:channel/never-created/1700000000000",
        ),
    ];

    for (case, channel_arn) in rows {
        for (operation, answer) in [
            (
                "JoinStorageSession",
                emulator.join_as_producer(region, channel_arn).await,
            ),
            (
                "JoinStorageSessionAsViewer",
                emulator
                    .join_as_viewer(region, channel_arn, "viewer-1")
                    .await,
            ),
        ] {
            assert_eq!(
                (
                    answer.status,
                    answer.error_code().as_str(),
                    answer.message().as_str()
                ),
                (404, "ResourceNotFoundException", CHANNEL_NOT_FOUND),
                "case {case:?} on {operation}: expected the fixed not-found sentence, got \
                 {answer:?}"
            );
            // The sentence interpolates nothing: not the channel name, the account id or
            // the Region the ARN carries, and not the ARN itself.
            let parts = webrtc_storage::state::parse_channel_arn(channel_arn)
                .unwrap_or_else(|| panic!("case {case:?}: the row's ARN must parse"));
            for leaked in [
                parts.name,
                parts.account_id,
                parts.region,
                parts.creation_time,
                channel_arn,
            ] {
                assert!(
                    !answer.message().contains(leaked),
                    "case {case:?} on {operation}: the sentence must not carry {leaked:?}, got \
                     {:?}",
                    answer.message()
                );
            }
        }
    }

    // The refusals changed nothing for the live channel: it is still joinable, and its
    // session served only its own joins.
    let still_served = emulator.join_as_producer(region, &live_arn).await;
    assert!(
        still_served.ok(),
        "case {case:?}: the live channel must still serve a join, got {still_served:?}"
    );
    assert_eq!(
        emulator.joins_served(&live_arn),
        2,
        "case {case:?}: the live channel's session must count its two joins, got {}",
        emulator.joins_served(&live_arn)
    );
}

/// The same channel ARN with its trailing creation-time segment moved on by one: a
/// well-formed channel ARN of the same account, Region and name that no channel carries.
fn resuffixed(channel_arn: &str) -> String {
    let parts = webrtc_storage::state::parse_channel_arn(channel_arn)
        .expect("the live channel's ARN parses");
    let next: u64 = parts
        .creation_time
        .parse::<u64>()
        .expect("the creation suffix is numeric")
        + 1;
    format!(
        "arn:{}:kinesisvideo:{}:{}:{}/{}/{}",
        parts.partition, parts.region, parts.account_id, parts.resource_type, parts.name, next
    )
}
