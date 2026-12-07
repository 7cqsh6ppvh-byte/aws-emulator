// SPDX-License-Identifier: CC0-1.0

//! A streaming-session window the archive holds no fragment in.
//!
//! The rule both streaming-session operations follow: once the documented
//! clauses on a range's own two timestamps admit it, WHERE that window sits
//! relative to the archive draws no refusal of its own — a window the stream
//! holds no fragment in is the absence the operations model, HTTP 404
//! `ResourceNotFoundException` with one entirely fixed sentence, and no session
//! is minted. The same window is admitted by `ListFragments`, which reports the
//! same emptiness as an empty fragment list, so the window is valid and only the
//! fragment set is empty.
//!
//! Every case drives one router carrying the archived-media reader AND the
//! Kinesis Video Streams control plane over ONE shared engine, so the stream is a
//! record the control plane really created and every request walks routing,
//! restJson1 deserialization, constraint validation and the handler.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as control_plane;
use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;
use smithy_server_runtime::MultiServiceRouter;

use archived_media::state::{from_epoch_millis, service_state, ArchivedStream, StoredFragment};

use crate::archived_media_read_path::media;

/// The host every request in this suite addresses: this emulator's own control
/// front door, never a real AWS host.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The region every request in this suite is signed for.
const REGION: &str = "us-east-1";

/// A fragment number shaped like a real one: a long, increasing decimal, as the
/// modelled `FragmentNumberString` (`^[0-9]+$`) admits.
const FRAGMENT_BASE: u64 = 9_134_385_233_318_143_200;

/// An hour, in seconds.
const HOUR_SECS: i64 = 60 * 60;

/// The retention the seeded stream carries, in hours.
const RETENTION_HOURS: i32 = 2;

/// The sentence a session request over a window the archive holds no fragment in
/// is answered with — entirely fixed text, naming neither the stream, nor the
/// window, nor any timestamp
/// (`smithy_query(query="doc",shape="ResourceNotFoundException")`: the two
/// streaming-session operations "throw this error if a session with a
/// `PlaybackMode` of `ON_DEMAND` or `LIVE_REPLAY` is requested for a stream that
/// has no fragments within the requested time range").
const NO_FRAGMENTS: &str = "No fragments found in the stream for the streaming request.";

/// One streaming-session operation: its route, the member it carries its
/// fragment selector in, and the member its session URL is reported in.
struct SessionOperation {
    path: &'static str,
    selector_member: &'static str,
    url_member: &'static str,
}

/// Both operations that mint a streaming session over a timestamp range. The rule
/// is the stream's, so neither protocol may differ on it.
const SESSION_OPERATIONS: &[SessionOperation] = &[
    SessionOperation {
        path: "/getHLSStreamingSessionURL",
        selector_member: "HLSFragmentSelector",
        url_member: "HLSStreamingSessionURL",
    },
    SessionOperation {
        path: "/getDASHStreamingSessionURL",
        selector_member: "DASHFragmentSelector",
        url_member: "DASHStreamingSessionURL",
    },
];

/// The playback modes whose session carries a timestamp range, which are the
/// modes this rule is stated for
/// (`smithy_query(query="doc",shape="ResourceNotFoundException")`: "a session with
/// a `PlaybackMode` of `ON_DEMAND` or `LIVE_REPLAY`").
const RANGED_PLAYBACK_MODES: [&str; 2] = ["ON_DEMAND", "LIVE_REPLAY"];

/// Which timestamp of a fragment a selector may read, both of which a window is
/// placed on
/// (`smithy_query(query="shape",shape="FragmentSelectorType")`).
const SELECTOR_TYPES: [&str; 2] = ["PRODUCER_TIMESTAMP", "SERVER_TIMESTAMP"];

/// One router over one engine, carrying both services.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(control_plane::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(archived_media::EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// POST one restJson1 call and answer its status, its error code and its
    /// parsed body.
    async fn call(&self, path: &str, body: serde_json::Value) -> (u16, String, serde_json::Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{ENDPOINT_HOST}{path}"))
            .header("host", ENDPOINT_HOST)
            .header("content-type", "application/json")
            // The SigV4 credential scope routes the request and names its
            // region; the signature itself is not checked here.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/kinesisvideo/\
                     aws4_request, SignedHeaders=host, Signature=0"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: serde_json::Value =
            serde_json::from_slice(&response.into_body()).unwrap_or(serde_json::Value::Null);
        let code = parsed
            .get("__type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string();
        (status, code, parsed)
    }

    /// Create `name` with [`RETENTION_HOURS`] of retention and wait until the
    /// control plane reports it `ACTIVE`, the one status an archived-media read
    /// serves.
    ///
    /// Waits for the CONDITION, not for a span: it looks again until the status
    /// holds, under a deadline far longer than the transition needs.
    async fn active_stream(&self, name: &str) -> String {
        let (status, _, body) = self
            .call(
                "/createStream",
                serde_json::json!({
                    "StreamName": name,
                    "DataRetentionInHours": RETENTION_HOURS,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case create {name:?}: expected HTTP 200, got {status} with {body:?}"
        );
        let arn = body
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case create {name:?}: no StreamARN in {body:?}"))
            .to_string();

        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut last = String::new();
        while std::time::Instant::now() < deadline {
            let (status, _, body) = self
                .call("/describeStream", serde_json::json!({ "StreamName": name }))
                .await;
            assert_eq!(
                status, 200,
                "case describe {name:?}: expected HTTP 200, got {status} with {body:?}"
            );
            last = body["StreamInfo"]["Status"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if last == "ACTIVE" {
                return arn;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("case create {name:?}: expected Status ACTIVE before the deadline, got {last:?}");
    }

    /// Put one fragment per instant in `at_secs` into `stream`'s archive, with one
    /// archived Matroska fragment of coded H.264 each.
    ///
    /// There is no ingest operation in this crate, so the archive is seeded
    /// through the reader's own state API, on the engine the router serves from,
    /// under the ARN the registry holds the stream with — the identity an archive
    /// belongs to. Each fragment carries ONE instant on both clocks, so a window
    /// holds the same fragments whichever timestamp a selector reads.
    fn seed_archive(&self, stream: &str, arn: &str, at_secs: &[i64]) {
        let state = service_state(&*self.engine).expect("the archived-media store");
        let mut state = state.lock();
        let mut archived = ArchivedStream::new(stream, REGION, SystemTime::now(), 0);
        archived.arn = arn.to_string();
        state.put_stream(archived);
        for (index, seconds) in at_secs.iter().enumerate() {
            let at = from_epoch_millis(seconds * 1_000);
            let index = u64::try_from(index).expect("a small index");
            assert!(
                state.append_fragment(
                    stream,
                    StoredFragment::new(
                        (FRAGMENT_BASE + index).to_string(),
                        at,
                        at,
                        2_000,
                        media(index),
                    ),
                ),
                "case seed {stream:?} fragment {index}: the archive must accept it"
            );
        }
    }

    /// How many streaming sessions this service holds.
    fn recorded_sessions(&self) -> usize {
        let state = service_state(&*self.engine).expect("the archived-media store");
        let held = state.lock().sessions.len();
        held
    }
}

/// Epoch seconds now, the instant every window is placed relative to.
fn now_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_secs(),
    )
    .expect("an epoch second this archive can hold")
}

/// RULE: a streaming-session range the documented clauses on its own two
/// timestamps admit is answered from the ARCHIVE, so a window the stream holds no
/// fragment in — wherever on the time line it sits — is HTTP 404
/// `ResourceNotFoundException` with the fixed sentence [`NO_FRAGMENTS`], with no
/// session minted, and never an argument refusal.
///
/// The rows differ along what the rule generalises over: where the empty window
/// sits relative to the media the archive holds (a hundred days before it, an
/// hour before it, between two of its fragments, just past its newest fragment,
/// past the clock) and how wide it is (a second, a minute, an hour, a day); and
/// each row is driven through both streaming-session operations, in both playback
/// modes that carry a range, on both timestamps a selector reads.
#[tokio::test]
async fn an_admitted_window_holding_no_fragment_is_the_no_fragments_answer() {
    // The archive sits an hour behind the clock and leaves a ten-minute GAP in
    // the middle, so a window can be empty without being outside the media
    // altogether.
    let head_secs = now_secs() - HOUR_SECS;
    let gap_start_secs = head_secs - 20 * 60;
    let archive_secs = [
        head_secs - 30 * 60,
        head_secs - 21 * 60,
        gap_start_secs + 10 * 60,
        head_secs,
    ];

    // (case, the window's start and end in seconds from the clock)
    let rows: &[(&str, i64, i64)] = &[
        (
            "a day wide, a hundred days before the archive",
            -100 * 24 * HOUR_SECS,
            -100 * 24 * HOUR_SECS + 24 * HOUR_SECS,
        ),
        (
            "an hour wide, ending an hour before the archive",
            -2 * HOUR_SECS - HOUR_SECS - 30 * 60,
            -2 * HOUR_SECS - 30 * 60,
        ),
        (
            "a minute wide, inside the gap between two fragments",
            -HOUR_SECS - 20 * 60 + 60,
            -HOUR_SECS - 20 * 60 + 120,
        ),
        (
            "a second wide, inside the gap between two fragments",
            -HOUR_SECS - 15 * 60,
            -HOUR_SECS - 15 * 60 + 1,
        ),
        (
            "a minute wide, just past the newest fragment",
            -HOUR_SECS + 60,
            -HOUR_SECS + 120,
        ),
        ("an hour wide, ending at the clock", -HOUR_SECS + 1, 0),
        ("a minute wide, past the clock", HOUR_SECS, HOUR_SECS + 60),
    ];

    let harness = Harness::new();
    let stream = "empty-window-stream";
    let arn = harness.active_stream(stream).await;
    harness.seed_archive(stream, &arn, &archive_secs);

    for (case, start_from_now_secs, end_from_now_secs) in rows {
        let now = now_secs();
        let start_secs = now + start_from_now_secs;
        let end_secs = now + end_from_now_secs;

        // The window itself is admitted: `ListFragments` over the same stream and
        // the same range answers 200 with no fragment at all, so only the
        // fragment set is empty.
        let (status, code, listed) = harness
            .call(
                "/listFragments",
                serde_json::json!({
                    "StreamName": stream,
                    "FragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": {
                            "StartTimestamp": start_secs,
                            "EndTimestamp": end_secs,
                        },
                    },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: ListFragments admits this window: expected HTTP 200, got {status} / \
             {code:?} with {listed:?}"
        );
        let fragments = listed["Fragments"].as_array().map_or(0, Vec::len);
        assert_eq!(
            fragments, 0,
            "case {case}: expected ListFragments to report no fragment, got {fragments} in \
             {listed:?}"
        );

        for operation in SESSION_OPERATIONS {
            for mode in RANGED_PLAYBACK_MODES {
                for selector_type in SELECTOR_TYPES {
                    let case = format!(
                        "{case} over {} in {mode} on {selector_type}",
                        operation.path
                    );
                    let (status, code, reported) = harness
                        .call(
                            operation.path,
                            serde_json::json!({
                                "StreamName": stream,
                                "PlaybackMode": mode,
                                operation.selector_member: {
                                    "FragmentSelectorType": selector_type,
                                    "TimestampRange": {
                                        "StartTimestamp": start_secs,
                                        "EndTimestamp": end_secs,
                                    },
                                },
                            }),
                        )
                        .await;
                    let message = reported["Message"].as_str().unwrap_or_default().to_string();
                    assert_eq!(
                        (status, code.as_str(), message.as_str()),
                        (404, "ResourceNotFoundException", NO_FRAGMENTS),
                        "case {case}: expected (404, \"ResourceNotFoundException\", \
                         {NO_FRAGMENTS:?}), got ({status}, {code:?}, {message:?})"
                    );
                    assert!(
                        reported[operation.url_member].is_null(),
                        "case {case}: a refused request reports no session URL, got {reported:?}"
                    );
                }
            }
        }
    }

    // Nothing was minted: every window above was answered as the absence it is.
    let sessions = harness.recorded_sessions();
    assert_eq!(
        sessions, 0,
        "expected no recorded streaming session over an empty window, held {sessions}"
    );
}

/// RULE (the same rule, from the other side): a window the archive DOES hold a
/// fragment in is minted, so the no-fragments answer turns on the fragment set
/// alone and not on where the window sits.
///
/// The rows differ along which media the window covers: the oldest fragment
/// alone, the two around the gap, the newest, and the whole archive — each on
/// both timestamps a selector reads, through both operations.
#[tokio::test]
async fn a_window_the_archive_holds_a_fragment_in_mints_a_session() {
    let head_secs = now_secs() - HOUR_SECS;
    let archive_secs = [
        head_secs - 30 * 60,
        head_secs - 21 * 60,
        head_secs - 10 * 60,
        head_secs,
    ];

    let harness = Harness::new();
    let stream = "held-window-stream";
    let arn = harness.active_stream(stream).await;
    harness.seed_archive(stream, &arn, &archive_secs);

    // (case, the window's start and end in seconds from the stream head)
    let rows: &[(&str, i64, i64)] = &[
        ("the oldest fragment alone", -31 * 60, -29 * 60),
        ("the two fragments around the gap", -22 * 60, -9 * 60),
        ("the newest fragment alone", -60, 60),
        ("the whole archive", -31 * 60, 60),
    ];

    for (case, start_from_head_secs, end_from_head_secs) in rows {
        for operation in SESSION_OPERATIONS {
            for selector_type in SELECTOR_TYPES {
                let case = format!("{case} over {} on {selector_type}", operation.path);
                let (status, code, reported) = harness
                    .call(
                        operation.path,
                        serde_json::json!({
                            "StreamName": stream,
                            "PlaybackMode": "ON_DEMAND",
                            operation.selector_member: {
                                "FragmentSelectorType": selector_type,
                                "TimestampRange": {
                                    "StartTimestamp": head_secs + start_from_head_secs,
                                    "EndTimestamp": head_secs + end_from_head_secs,
                                },
                            },
                        }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case}: expected HTTP 200, got {status} / {code:?} with {reported:?}"
                );
                let url = reported[operation.url_member].as_str().unwrap_or_default();
                assert!(
                    url.contains("://"),
                    "case {case}: expected a session URL, got {url:?} in {reported:?}"
                );
            }
        }
    }
}
