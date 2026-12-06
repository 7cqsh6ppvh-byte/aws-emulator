// SPDX-License-Identifier: CC0-1.0

//! `GetMedia`'s `PRODUCER_TIMESTAMP` and `SERVER_TIMESTAMP` start selectors over a log
//! whose fragments can SHARE an instant.
//!
//! The rule under test: a timestamp start selector starts the session with the FIRST
//! chunk carrying the newest timestamp that is not after the requested instant — the
//! earliest chunk that contains a fragment with that timestamp — so every chunk stamped
//! with the requested instant is delivered, and an instant older than every fragment
//! starts at the earliest chunk.
//!
//! The table spans the shapes a log's timestamps take — one instant shared by every
//! fragment, runs of equal instants followed by a singleton, all-distinct instants, and
//! a shared newest instant — crossed with where the requested instant falls (on a
//! fragment, inside its span, before every fragment, after every fragment) and with both
//! timestamp selectors. The two end-to-end cases drive the same rule through the real
//! ingest plane, where one `/putMedia` session stamps every fragment it takes with ONE
//! server instant and two Clusters may carry one timecode.
//!
//! The second table takes the same rule to a log whose index order and the order of the
//! stamps the selector reads DISAGREE — which a log held in one order only cannot avoid
//! for the other of its two stamps — where a fragment stamped at or after the requested
//! instant can sit at a LOWER index than the fragment that instant resolved to.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as control_plane;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;
use smithy_server_runtime::MultiServiceRouter;

use crate::get_media::{read_past_the_published_rate, split_payload};
use crate::put_media_ingest::{cluster, ingest_headers, Container};

/// The signing region every request in this suite uses.
const REGION: &str = "us-east-1";

/// The address every request in this suite arrives on.
const HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The epoch instant the seeded tables are laid out from, on a whole second.
const BASE_MILLIS: u64 = 1_700_000_000_000;

/// Where the stamps of the field the selector does NOT read start: far enough after
/// every requested instant that a handler reading the wrong field would resolve the
/// cursor to the earliest chunk instead.
const DECOY_OFFSET_MILLIS: u64 = 1_000_000;

/// An epoch-millisecond instant as the epoch-seconds number restJson1 binds a timestamp
/// from. Every instant this suite sends is a multiple of a quarter second, which an `f64`
/// carries exactly.
fn as_epoch_seconds(millis: u64) -> serde_json::Value {
    serde_json::json!(millis as f64 / 1000.0)
}

/// One router over one engine carrying the control plane that creates a stream and this
/// ingest/media service that writes and reads its media.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(control_plane::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(media::EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// The SigV4 credential scope every request carries: its service field is the routing
    /// key the Kinesis Video services share.
    fn authorization() -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261123/{REGION}/kinesisvideo/\
             aws4_request, SignedHeaders=host, Signature=0000"
        )
    }

    async fn call(&self, path: &str, body: &serde_json::Value) -> http::Response<Bytes> {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{HOST}{path}"))
            .header("host", HOST)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization())
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.router.dispatch(request).await
    }

    /// POST one ingest session: the headers a producer sends and the container as its
    /// body.
    async fn put_media(
        &self,
        headers: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> http::Response<Bytes> {
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{HOST}/putMedia"))
            .header("host", HOST)
            .header("authorization", Self::authorization());
        for (name, value) in headers {
            request = request.header(*name, value.clone());
        }
        self.router
            .dispatch(
                request
                    .body(Bytes::from(body))
                    .expect("a well-formed request"),
            )
            .await
    }

    /// Create `name` through the control plane and answer the `StreamARN` it minted.
    async fn create_stream(&self, name: &str) -> String {
        let response = self
            .call("/createStream", &serde_json::json!({ "StreamName": name }))
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case \"create {name}\": expected 200, got {} {}",
            response.status().as_u16(),
            text(&response)
        );
        json(&response)
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case \"create {name}\": no StreamARN in the answer"))
            .to_string()
    }

    /// Seed one fragment per `(producer, server)` millisecond pair into the stream's media
    /// log through the producer entry point, and answer the chunk bytes each was seeded
    /// with.
    fn seed(&self, stream_name: &str, stamps: &[(u64, u64)]) -> Vec<Vec<u8>> {
        let state = media::state::service_state(&*self.engine).expect("the media store");
        let mut store = state.lock();
        stamps
            .iter()
            .enumerate()
            .map(|(index, (producer, server))| {
                let chunk = format!("chunk-{index}-of-{stream_name}").into_bytes();
                store
                    .put_fragment(
                        &*self.engine,
                        Some(stream_name),
                        None,
                        chunk.clone(),
                        at(*producer),
                        at(*server),
                    )
                    .expect("the created stream accepts produced media");
                chunk
            })
            .collect()
    }

    /// The chunks this service's media log holds for the stream `arn` names, in order.
    fn stored_chunks(&self, arn: &str) -> Vec<Vec<u8>> {
        let state = media::state::service_state(&*self.engine).expect("the media store");
        let store = state.lock();
        store
            .log_by_arn(arn)
            .map(|log| {
                log.fragments
                    .iter()
                    .map(|fragment| fragment.chunk.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `GetMedia` with `selector`, naming the stream by name. A read the stream's published
    /// rate refuses is a look-again
    /// ([`crate::get_media::read_past_the_published_rate`]), because a case here walks a
    /// table of instants against ONE stream.
    async fn get_media(
        &self,
        stream_name: &str,
        selector: serde_json::Value,
    ) -> http::Response<Bytes> {
        let body = serde_json::json!({ "StreamName": stream_name, "StartSelector": selector });
        read_past_the_published_rate(|| self.call("/getMedia", &body)).await
    }
}

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

fn json(response: &http::Response<Bytes>) -> serde_json::Value {
    serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null)
}

fn text(response: &http::Response<Bytes>) -> String {
    String::from_utf8_lossy(response.body()).to_string()
}

fn error_code(response: &http::Response<Bytes>) -> String {
    response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

/// What one delivered chunk's framing reports, read out of its own MKV tags
/// (`GetMediaOutput$Payload`).
#[derive(Debug, Clone)]
struct Framing {
    /// `AWS_KINESISVIDEO_FRAGMENT_NUMBER`.
    number: String,
    /// `AWS_KINESISVIDEO_SERVER_TIMESTAMP`, in epoch milliseconds.
    server_millis: u64,
    /// `AWS_KINESISVIDEO_PRODUCER_TIMESTAMP`, in epoch milliseconds.
    producer_millis: u64,
    /// `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW`: "how far behind the chunk returned in the
    /// response is from the latest chunk on the stream".
    millis_behind_now: i64,
}

/// The framing of every chunk a payload delivered, given the media bytes the expected
/// chunks hold. The one reader of a payload's tags in this suite.
fn delivered(case: &str, payload: &[u8], expected_media: &[Vec<u8>]) -> Vec<Framing> {
    let borrowed: Vec<&[u8]> = expected_media.iter().map(Vec::as_slice).collect();
    split_payload(case, payload, &borrowed)
        .iter()
        .map(|chunk| {
            let millis = |name: &str| chunk.tag(name).parse::<u64>().unwrap_or_default();
            Framing {
                number: chunk.tag("AWS_KINESISVIDEO_FRAGMENT_NUMBER"),
                server_millis: millis("AWS_KINESISVIDEO_SERVER_TIMESTAMP"),
                producer_millis: millis("AWS_KINESISVIDEO_PRODUCER_TIMESTAMP"),
                millis_behind_now: chunk
                    .tag("AWS_KINESISVIDEO_MILLIS_BEHIND_NOW")
                    .parse::<i64>()
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// The fragment numbers a payload's framing reported, in the order it delivered them.
fn numbers_of(framings: &[Framing]) -> Vec<String> {
    framings
        .iter()
        .map(|framing| framing.number.clone())
        .collect()
}

/// One seeded case: the stamps the selector's own field carries, the instant requested,
/// and the index of the first fragment the session must deliver.
struct Row {
    case: &'static str,
    /// Milliseconds after [`BASE_MILLIS`], one per fragment, in log order.
    stamps: &'static [u64],
    /// The requested instant, in milliseconds after [`BASE_MILLIS`].
    wanted: u64,
    expected_start: usize,
}

/// RULE: a timestamp start selector starts with the FIRST chunk carrying the newest
/// timestamp that is not after the requested instant, so a run of fragments sharing one
/// instant is delivered whole; an instant older than every fragment starts at the
/// earliest chunk.
#[tokio::test]
async fn a_timestamp_selector_starts_at_the_first_chunk_carrying_the_requested_instant() {
    // One instant shared by every fragment — the shape this crate's own ingest plane
    // writes, stamping a whole session with one server instant.
    const ALL_SHARED: &[u64] = &[10_000, 10_000, 10_000];
    // Two runs of equal instants, then a singleton.
    const RUNS: &[u64] = &[10_000, 10_000, 14_000, 14_000, 18_000];
    // All-distinct instants: the already-correct shape, which must not move.
    const DISTINCT: &[u64] = &[10_000, 12_000, 14_000];
    // Only the NEWEST instant is shared.
    const NEWEST_SHARED: &[u64] = &[10_000, 12_000, 12_000];

    let rows = [
        Row {
            case: "one shared instant, requested exactly",
            stamps: ALL_SHARED,
            wanted: 10_000,
            expected_start: 0,
        },
        Row {
            case: "one shared instant, requested after it",
            stamps: ALL_SHARED,
            wanted: 12_500,
            expected_start: 0,
        },
        Row {
            case: "one shared instant, requested before it",
            stamps: ALL_SHARED,
            wanted: 5_000,
            expected_start: 0,
        },
        Row {
            case: "runs: the first run's instant, requested exactly",
            stamps: RUNS,
            wanted: 10_000,
            expected_start: 0,
        },
        Row {
            case: "runs: inside the first run's span",
            stamps: RUNS,
            wanted: 12_000,
            expected_start: 0,
        },
        Row {
            case: "runs: the second run's instant, requested exactly",
            stamps: RUNS,
            wanted: 14_000,
            expected_start: 2,
        },
        Row {
            case: "runs: inside the second run's span",
            stamps: RUNS,
            wanted: 15_250,
            expected_start: 2,
        },
        Row {
            case: "runs: the singleton's instant, requested exactly",
            stamps: RUNS,
            wanted: 18_000,
            expected_start: 4,
        },
        Row {
            case: "runs: after every fragment",
            stamps: RUNS,
            wanted: 30_000,
            expected_start: 4,
        },
        Row {
            case: "distinct: the second fragment's instant, requested exactly",
            stamps: DISTINCT,
            wanted: 12_000,
            expected_start: 1,
        },
        Row {
            case: "distinct: inside the second fragment's span",
            stamps: DISTINCT,
            wanted: 12_500,
            expected_start: 1,
        },
        Row {
            case: "distinct: after every fragment",
            stamps: DISTINCT,
            wanted: 30_000,
            expected_start: 2,
        },
        Row {
            case: "distinct: before every fragment",
            stamps: DISTINCT,
            wanted: 5_000,
            expected_start: 0,
        },
        Row {
            case: "a shared newest instant, requested exactly",
            stamps: NEWEST_SHARED,
            wanted: 12_000,
            expected_start: 1,
        },
        Row {
            case: "a shared newest instant, requested after every fragment",
            stamps: NEWEST_SHARED,
            wanted: 30_000,
            expected_start: 1,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        for selector_type in ["PRODUCER_TIMESTAMP", "SERVER_TIMESTAMP"] {
            let case = format!("{} [{selector_type}]", row.case);
            let harness = Harness::new();
            let stream_name = format!("ts-cursor-{index}-{selector_type}");
            harness.create_stream(&stream_name).await;

            // The field the selector does NOT read carries distinct stamps far after
            // every requested instant, so a read of the wrong field cannot pass.
            let stamps: Vec<(u64, u64)> = row
                .stamps
                .iter()
                .enumerate()
                .map(|(fragment, offset)| {
                    let own = BASE_MILLIS + offset;
                    let decoy =
                        BASE_MILLIS + DECOY_OFFSET_MILLIS + (fragment as u64) * 1_000;
                    if selector_type == "PRODUCER_TIMESTAMP" {
                        (own, decoy)
                    } else {
                        (decoy, own)
                    }
                })
                .collect();
            let chunks = harness.seed(&stream_name, &stamps);

            let response = harness
                .get_media(
                    &stream_name,
                    serde_json::json!({
                        "StartSelectorType": selector_type,
                        "StartTimestamp": as_epoch_seconds(BASE_MILLIS + row.wanted),
                    }),
                )
                .await;
            assert_eq!(
                response.status().as_u16(),
                200,
                "case {case:?}: expected 200, got {} ({})",
                response.status().as_u16(),
                error_code(&response)
            );

            let expected_media: Vec<Vec<u8>> = chunks[row.expected_start..].to_vec();
            let got = delivered(&case, response.body(), &expected_media);
            let want: Vec<String> = (row.expected_start..row.stamps.len())
                .map(|fragment| (fragment + 1).to_string())
                .collect();
            let numbers = numbers_of(&got);
            assert_eq!(
                numbers, want,
                "case {case:?}: expected fragments {want:?}, got {numbers:?}"
            );

            // And the chunk the session starts with really is stamped with the instant
            // the cursor was resolved from: the newest stamp not after the request.
            let expected_stamp = BASE_MILLIS
                + row
                    .stamps
                    .iter()
                    .copied()
                    .filter(|offset| *offset <= row.wanted)
                    .max()
                    .unwrap_or(row.stamps[0]);
            let first = got
                .first()
                .unwrap_or_else(|| panic!("case {case:?}: the session delivered no chunk"));
            let actual = if selector_type == "PRODUCER_TIMESTAMP" {
                first.producer_millis
            } else {
                first.server_millis
            };
            assert_eq!(
                actual, expected_stamp,
                "case {case:?}: expected the first delivered chunk stamped {expected_stamp}, \
                 got {actual}"
            );
        }
    }
}

/// RULE: the instant a timestamp selector names is read at MILLISECOND resolution — the
/// resolution this log stamps a fragment at — so the cursor lands on the fragment stamped
/// with the instant the request named, whatever that instant's sub-second part. These
/// protocols carry a timestamp as epoch SECONDS with a fractional part, and a decimal
/// fraction of a second is not a binary fraction (`…9.484` arrives as `…9.48399996…`), so
/// a sub-second part taken as it arrives would resolve the cursor a millisecond early and
/// start the session one fragment too soon.
///
/// The rows differ along the sub-second part of the requested instant — four neighbouring
/// milliseconds, none of them a fraction a double holds exactly — over fragments one
/// millisecond apart, and over both timestamp selectors.
#[tokio::test]
async fn a_requested_instant_resolves_the_cursor_at_the_millisecond_it_names() {
    // One fragment per millisecond, at sub-second offsets no binary double holds exactly,
    // so each row has to distinguish its own millisecond from its neighbour's.
    const STAMPS: &[u64] = &[9_483, 9_484, 9_485, 9_999];

    for (index, wanted) in STAMPS.iter().copied().enumerate() {
        for selector_type in ["PRODUCER_TIMESTAMP", "SERVER_TIMESTAMP"] {
            let case = format!("the instant {wanted} ms after the base [{selector_type}]");
            let harness = Harness::new();
            let stream_name = format!("ts-millis-{index}-{selector_type}");
            harness.create_stream(&stream_name).await;

            // The field the selector does NOT read carries distinct stamps far after every
            // requested instant, so a read of the wrong field cannot pass.
            let stamps: Vec<(u64, u64)> = STAMPS
                .iter()
                .enumerate()
                .map(|(fragment, offset)| {
                    let own = BASE_MILLIS + offset;
                    let decoy = BASE_MILLIS + DECOY_OFFSET_MILLIS + (fragment as u64) * 1_000;
                    if selector_type == "PRODUCER_TIMESTAMP" {
                        (own, decoy)
                    } else {
                        (decoy, own)
                    }
                })
                .collect();
            let chunks = harness.seed(&stream_name, &stamps);

            let response = harness
                .get_media(
                    &stream_name,
                    serde_json::json!({
                        "StartSelectorType": selector_type,
                        "StartTimestamp": as_epoch_seconds(BASE_MILLIS + wanted),
                    }),
                )
                .await;
            assert_eq!(
                response.status().as_u16(),
                200,
                "case {case:?}: expected 200, got {} ({})",
                response.status().as_u16(),
                error_code(&response)
            );

            let expected_media: Vec<Vec<u8>> = chunks[index..].to_vec();
            let got = delivered(&case, response.body(), &expected_media);
            let numbers = numbers_of(&got);
            let want: Vec<String> = (index..STAMPS.len())
                .map(|fragment| (fragment + 1).to_string())
                .collect();
            assert_eq!(
                numbers, want,
                "case {case:?}: the session must start at the fragment stamped with the \
                 instant named, expected fragments {want:?}, got {numbers:?}"
            );
        }
    }
}

/// RULE, through the real ingest plane: one `/putMedia` session stamps every fragment it
/// takes with ONE server instant, so a `SERVER_TIMESTAMP` read at that instant delivers
/// the whole session rather than its newest fragment alone.
#[tokio::test]
async fn one_ingest_sessions_fragments_are_read_from_the_first_of_their_shared_server_instant()
{
    let harness = Harness::new();
    let stream_name = "shared-server-instant";
    let arn = harness.create_stream(stream_name).await;

    // The producer start timestamp: a whole second in the past, as a producer's first
    // fragment is stamped.
    let producer_start = SystemTime::UNIX_EPOCH + Duration::from_millis(1_761_000_000_000);
    let container = Container::of(vec![
        cluster(0, 2, 33, 0xA1),
        cluster(1000, 2, 33, 0xB2),
        cluster(2000, 2, 33, 0xC3),
    ]);
    let response = harness
        .put_media(
            &ingest_headers(
                ("x-amzn-stream-name", stream_name.to_string()),
                "RELATIVE",
                producer_start,
            ),
            container.bytes(),
        )
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case \"ingest three clusters\": expected 200, got {} ({}) {}",
        response.status().as_u16(),
        error_code(&response),
        text(&response)
    );

    let stored = harness.stored_chunks(&arn);
    assert_eq!(
        stored.len(),
        3,
        "case \"ingest three clusters\": expected three persisted fragments, got {}",
        stored.len()
    );

    // What the session itself reports: every fragment of it carries the SAME server
    // instant, which is the premise the selector has to serve.
    let response = harness
        .get_media(stream_name, serde_json::json!({"StartSelectorType": "EARLIEST"}))
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case \"read the whole session\": expected 200, got {} ({})",
        response.status().as_u16(),
        error_code(&response)
    );
    let chunks = delivered("read the whole session", response.body(), &stored);
    let instants: Vec<u64> = chunks
        .iter()
        .map(|framing| framing.server_millis)
        .collect();
    assert!(
        instants.iter().all(|instant| *instant == instants[0]),
        "case \"read the whole session\": expected one server instant for the session, \
         got {instants:?}"
    );

    // The requested instant, named in whole seconds — the exact form an epoch-seconds
    // timestamp takes — one second past the instant the session reported. Every fragment
    // of the session is stamped before it, so the newest stamp not after it is the
    // session's own, and the read starts at the FIRST fragment carrying it.
    let wanted = (instants[0] / 1000 + 1) * 1000;
    let response = harness
        .get_media(
            stream_name,
            serde_json::json!({
                "StartSelectorType": "SERVER_TIMESTAMP",
                "StartTimestamp": as_epoch_seconds(wanted),
            }),
        )
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case \"SERVER_TIMESTAMP on the session's instant\": expected 200, got {} ({})",
        response.status().as_u16(),
        error_code(&response)
    );
    let got = delivered(
        "SERVER_TIMESTAMP on the session's instant",
        response.body(),
        &stored,
    );
    let numbers = numbers_of(&got);
    assert_eq!(
        numbers,
        vec!["1".to_string(), "2".to_string(), "3".to_string()],
        "case \"SERVER_TIMESTAMP on the session's instant\": expected the whole session, \
         got {numbers:?}"
    );
}

/// RULE, through the real ingest plane: two Clusters carrying ONE timecode become two
/// fragments with one producer instant, and a `PRODUCER_TIMESTAMP` read at that instant
/// starts with the first of them.
#[tokio::test]
async fn two_clusters_on_one_timecode_are_both_read_from_their_producer_instant() {
    let harness = Harness::new();
    let stream_name = "shared-producer-instant";
    let arn = harness.create_stream(stream_name).await;

    let start_millis = 1_761_000_000_000u64;
    let producer_start = SystemTime::UNIX_EPOCH + Duration::from_millis(start_millis);
    // The third Cluster repeats the second's timecode, which the ingest plane accepts:
    // only a timecode moving BACKWARDS is a fault.
    let container = Container::of(vec![
        cluster(0, 2, 20, 0x11),
        cluster(1000, 2, 20, 0x22),
        cluster(1000, 2, 20, 0x33),
    ]);
    let response = harness
        .put_media(
            &ingest_headers(
                ("x-amzn-stream-name", stream_name.to_string()),
                "RELATIVE",
                producer_start,
            ),
            container.bytes(),
        )
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case \"ingest two clusters on one timecode\": expected 200, got {} ({}) {}",
        response.status().as_u16(),
        error_code(&response),
        text(&response)
    );

    let stored = harness.stored_chunks(&arn);
    assert_eq!(
        stored.len(),
        3,
        "case \"ingest two clusters on one timecode\": expected three persisted fragments, \
         got {}",
        stored.len()
    );

    // The shared producer instant is the second Cluster's: the read must start at the
    // first fragment carrying it, not at the last.
    let rows: [(&str, u64, usize); 2] = [
        ("PRODUCER_TIMESTAMP on the shared instant", start_millis + 1000, 1),
        ("PRODUCER_TIMESTAMP on the first fragment", start_millis, 0),
    ];
    for (case, wanted, expected_start) in rows {
        let response = harness
            .get_media(
                stream_name,
                serde_json::json!({
                    "StartSelectorType": "PRODUCER_TIMESTAMP",
                    "StartTimestamp": as_epoch_seconds(wanted),
                }),
            )
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: expected 200, got {} ({})",
            response.status().as_u16(),
            error_code(&response)
        );
        let expected_media: Vec<Vec<u8>> = stored[expected_start..].to_vec();
        let got = delivered(case, response.body(), &expected_media);
        let numbers = numbers_of(&got);
        let want: Vec<String> = (expected_start..stored.len())
            .map(|fragment| (fragment + 1).to_string())
            .collect();
        assert_eq!(
            numbers, want,
            "case {case:?}: expected fragments {want:?}, got {numbers:?}"
        );
        // Nothing older than the requested instant is delivered: the cursor moved to it,
        // it did not fall back to the earliest chunk.
        for framing in &got {
            let (number, producer) = (&framing.number, framing.producer_millis);
            assert!(
                producer >= wanted,
                "case {case:?}: fragment {number} carries producer instant {producer}, \
                 which is before the requested {wanted}"
            );
        }
    }
}

/// One log whose index order and the order of the stamps a timestamp selector reads
/// DISAGREE, and the instants to request against it.
struct OutOfOrder {
    case: &'static str,
    /// The stamps of the field the selector reads, in milliseconds after [`BASE_MILLIS`],
    /// one per fragment, in LOG order — never sorted, so index order and stamp order
    /// disagree.
    stamps: &'static [u64],
    /// The instants to request, each with the index of the first fragment the read must
    /// deliver — written out per row rather than computed, so the table is its own oracle.
    reads: &'static [(u64, usize)],
}

/// RULE: a timestamp start selector's session is a contiguous run of the log to its end,
/// so it starts at the LOWEST-indexed fragment stamped at or after the instant the cursor
/// resolves to — the newest stamp not after the requested one — and no fragment stamped at
/// or after that instant is left undelivered, whatever the log's index order. A log is
/// held in ONE order, so for the other of a fragment's two stamps index order and stamp
/// order need not agree, and the first fragment CARRYING the resolved stamp can sit behind
/// a fragment stamped later.
///
/// Its corollary, asserted over each row: the delivered run can only SHRINK as the
/// requested instant moves later, and every chunk reports its distance from the newest
/// chunk on the stream — the greatest server stamp the log carries, not the stamp of its
/// last element.
///
/// The rows differ along WHERE the out-of-order stamp sits (first index, middle, last),
/// how far the order is from sorted (one displaced stamp, fully reversed), whether a stamp
/// is shared, and how many fragments the log holds (one, three, five); each is crossed with
/// both timestamp selectors and with instants before every stamp, on each stamp, between
/// two of them and after all of them. Each read states the index it must start at.
///
/// The SERVER crossing of each row is the state the ingest plane really writes — one
/// session's fragments all carry its own receipt instant, and a later session's fragment is
/// placed at its capture instant, which can be any index. The PRODUCER crossing seeds a log
/// whose index order is not capture order, which that plane never writes
/// (`ingest_fragment` places a fragment AT its capture instant), so those rows assert the
/// weaker thing worth asserting: that one rule resolves the cursor whichever of the two
/// stamps the selector reads.
#[tokio::test]
async fn a_timestamp_selector_omits_no_fragment_stamped_at_or_after_the_requested_instant() {
    // The newest stamp at the first index: the shape a session received later but captured
    // earlier leaves behind.
    const NEWEST_FIRST: &[u64] = &[30_000, 10_000, 20_000];
    // The newest stamp in the middle of the log.
    const NEWEST_IN_THE_MIDDLE: &[u64] = &[10_000, 30_000, 20_000];
    // The oldest stamp at the last index.
    const OLDEST_LAST: &[u64] = &[10_000, 20_000, 5_000];
    // Index order exactly against stamp order.
    const REVERSED: &[u64] = &[30_000, 20_000, 10_000];
    // One stamp shared by two fragments the log does not hold together.
    const SHARED_OUT_OF_ORDER: &[u64] = &[20_000, 10_000, 20_000];
    // A longer log with one late arrival inside it.
    const ONE_LATE_ARRIVAL: &[u64] = &[10_000, 12_000, 40_000, 14_000, 16_000];
    // A single fragment: the degenerate log, where every read starts at it.
    const ONE_FRAGMENT: &[u64] = &[10_000];

    let rows = [
        OutOfOrder {
            // Every read starts at index 0: the fragment stamped newest sits there, so no
            // read of an instant it is at or after may leave it behind.
            case: "the newest stamp at the first index",
            stamps: NEWEST_FIRST,
            reads: &[
                (5_000, 0),
                (10_000, 0),
                (15_000, 0),
                (20_000, 0),
                (30_000, 0),
                (40_000, 0),
            ],
        },
        OutOfOrder {
            case: "the newest stamp in the middle",
            stamps: NEWEST_IN_THE_MIDDLE,
            reads: &[
                (5_000, 0),
                (10_000, 0),
                (20_000, 1),
                (25_000, 1),
                (30_000, 1),
                (40_000, 1),
            ],
        },
        OutOfOrder {
            case: "the oldest stamp at the last index",
            stamps: OLDEST_LAST,
            reads: &[
                (2_500, 0),
                (5_000, 0),
                (7_500, 0),
                (10_000, 0),
                (20_000, 1),
                (30_000, 1),
            ],
        },
        OutOfOrder {
            case: "index order against stamp order",
            stamps: REVERSED,
            reads: &[(5_000, 0), (10_000, 0), (20_000, 0), (30_000, 0), (40_000, 0)],
        },
        OutOfOrder {
            case: "a stamp shared by two fragments the log holds apart",
            stamps: SHARED_OUT_OF_ORDER,
            reads: &[(5_000, 0), (10_000, 0), (15_000, 0), (20_000, 0), (25_000, 0)],
        },
        OutOfOrder {
            case: "one late arrival inside a longer log",
            stamps: ONE_LATE_ARRIVAL,
            reads: &[
                (10_000, 0),
                (12_000, 1),
                (14_000, 2),
                (16_000, 2),
                (40_000, 2),
                (50_000, 2),
            ],
        },
        OutOfOrder {
            case: "a single fragment",
            stamps: ONE_FRAGMENT,
            reads: &[(5_000, 0), (10_000, 0), (20_000, 0)],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        for selector_type in ["PRODUCER_TIMESTAMP", "SERVER_TIMESTAMP"] {
            let harness = Harness::new();
            let stream_name = format!("ts-unordered-{index}-{selector_type}");
            harness.create_stream(&stream_name).await;

            // The field the selector does NOT read carries distinct stamps far after every
            // requested instant, so a read of the wrong field cannot pass.
            let stamps: Vec<(u64, u64)> = row
                .stamps
                .iter()
                .enumerate()
                .map(|(fragment, offset)| {
                    let own = BASE_MILLIS + offset;
                    let decoy = BASE_MILLIS + DECOY_OFFSET_MILLIS + (fragment as u64) * 1_000;
                    if selector_type == "PRODUCER_TIMESTAMP" {
                        (own, decoy)
                    } else {
                        (decoy, own)
                    }
                })
                .collect();
            let chunks = harness.seed(&stream_name, &stamps);
            // What every chunk's distance from the newest chunk is measured from: the
            // GREATEST server stamp the log carries, which for a log whose server stamps
            // are out of index order is not its last element's.
            let newest_server = stamps
                .iter()
                .map(|(_, server)| *server)
                .max()
                .unwrap_or_default();

            // Rows of `(requested instant, how many chunks the read delivered)`, for the
            // monotonicity the selector owes across its own instants.
            let mut delivered_counts: Vec<(u64, usize)> = Vec::new();

            for (wanted, expected_start) in row.reads.iter().copied() {
                let case = format!("{} [{selector_type}] at +{wanted} ms", row.case);
                // The instant the cursor resolves to: the newest stamp the log carries that
                // is not after the requested one, which is the selector's own definition of
                // the chunk a read starts with.
                let covering = row
                    .stamps
                    .iter()
                    .copied()
                    .filter(|stamp| *stamp <= wanted)
                    .max();

                let response = harness
                    .get_media(
                        &stream_name,
                        serde_json::json!({
                            "StartSelectorType": selector_type,
                            "StartTimestamp": as_epoch_seconds(BASE_MILLIS + wanted),
                        }),
                    )
                    .await;
                assert_eq!(
                    response.status().as_u16(),
                    200,
                    "case {case:?}: expected 200, got {} ({})",
                    response.status().as_u16(),
                    error_code(&response)
                );

                let expected_media: Vec<Vec<u8>> = chunks[expected_start..].to_vec();
                let got = delivered(&case, response.body(), &expected_media);
                let numbers = numbers_of(&got);
                let want: Vec<String> = (expected_start..row.stamps.len())
                    .map(|fragment| (fragment + 1).to_string())
                    .collect();
                assert_eq!(
                    numbers, want,
                    "case {case:?}: expected fragments {want:?}, got {numbers:?}"
                );

                // The rule itself, stated over the fragments rather than over the cursor:
                // nothing stamped at or after the resolved instant is left undelivered.
                for (fragment, stamp) in row.stamps.iter().copied().enumerate() {
                    if covering.is_none_or(|covering| stamp >= covering) {
                        let number = (fragment + 1).to_string();
                        assert!(
                            numbers.contains(&number),
                            "case {case:?}: fragment {number}, stamped at +{stamp} ms, is at or \
                             after the resolved instant {covering:?} and was not delivered; \
                             got {numbers:?}"
                        );
                    }
                }

                // And every delivered chunk's distance from the newest chunk on the stream
                // is measured from the greatest server stamp the log carries.
                for framing in &got {
                    let (number, server, behind) = (
                        &framing.number,
                        framing.server_millis,
                        framing.millis_behind_now,
                    );
                    let expected =
                        i64::try_from(newest_server.saturating_sub(server)).unwrap_or(i64::MAX);
                    assert_eq!(
                        behind, expected,
                        "case {case:?}: fragment {number}, received at {server}, must report \
                         {expected} ms behind the newest chunk ({newest_server}), got {behind}"
                    );
                }

                delivered_counts.push((wanted, got.len()));
            }

            // Asking for a LATER instant can never deliver more: the cursor only moves
            // forward as the requested instant does.
            delivered_counts.sort_unstable();
            assert!(
                delivered_counts
                    .windows(2)
                    .all(|pair| pair[0].1 >= pair[1].1),
                "case \"{} [{selector_type}]\": a later instant must not deliver more chunks, \
                 got (instant, chunks) {delivered_counts:?}",
                row.case
            );
        }
    }
}

/// RULE, through the real ingest plane: a producer session naming capture instants an
/// earlier session already covered is accepted and its fragment takes its place in capture
/// order, so the fragment the service received LAST can sit at a lower index than one it
/// received earlier — and a `SERVER_TIMESTAMP` read at the earlier session's instant still
/// delivers both, because every fragment received at or after the resolved instant is
/// delivered.
#[tokio::test]
async fn a_server_timestamp_read_delivers_a_fragment_received_after_the_requested_instant() {
    let harness = Harness::new();
    let stream_name = "received-after-the-requested-instant";
    let arn = harness.create_stream(stream_name).await;

    // One baseline for both sessions, so the second session's single Cluster is captured
    // ten seconds BEFORE the first session's — which the ingest plane accepts, because a
    // new connection states its own baseline.
    let producer_start = SystemTime::UNIX_EPOCH + Duration::from_millis(1_761_000_000_000);
    for (case, timecode, marker) in [
        ("the first session, captured later", 20_000u64, 0xA1u8),
        ("the second session, captured earlier", 10_000, 0xB2),
    ] {
        let response = harness
            .put_media(
                &ingest_headers(
                    ("x-amzn-stream-name", stream_name.to_string()),
                    "RELATIVE",
                    producer_start,
                ),
                Container::of(vec![cluster(timecode, 2, 33, marker)]).bytes(),
            )
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: expected 200, got {} ({}) {}",
            response.status().as_u16(),
            error_code(&response),
            text(&response)
        );
    }

    let stored = harness.stored_chunks(&arn);
    assert_eq!(
        stored.len(),
        2,
        "case \"two sessions\": expected two persisted fragments, got {}",
        stored.len()
    );

    // The log is in capture order, so the fragment the service received LAST — number 2,
    // captured ten seconds earlier — is the one at index 0, while the payload answers that
    // run in the order this operation documents for the stream it returns: by fragment
    // number.
    let answered_media: Vec<Vec<u8>> = stored.iter().rev().cloned().collect();
    let whole = harness
        .get_media(
            stream_name,
            serde_json::json!({"StartSelectorType": "EARLIEST"}),
        )
        .await;
    assert_eq!(
        whole.status().as_u16(),
        200,
        "case \"read the whole log\": expected 200, got {} ({})",
        whole.status().as_u16(),
        error_code(&whole)
    );
    let held = delivered("read the whole log", whole.body(), &answered_media);
    let order = numbers_of(&held);
    assert_eq!(
        order,
        vec!["1".to_string(), "2".to_string()],
        "case \"read the whole log\": expected the chunks in fragment-number order, got \
         {order:?}"
    );
    let newest_server = held
        .iter()
        .map(|framing| framing.server_millis)
        .max()
        .unwrap_or_default();
    // The instant the second-received fragment reached the service, which is the instant
    // the first session's own read resolves to.
    let first_received = held
        .iter()
        .find(|framing| framing.number == "1")
        .map(|framing| framing.server_millis)
        .unwrap_or_default();

    // Every chunk reports its distance from the chunk received most recently, whichever
    // index that chunk sits at.
    for framing in &held {
        let (number, server, behind) = (
            &framing.number,
            framing.server_millis,
            framing.millis_behind_now,
        );
        let expected = i64::try_from(newest_server.saturating_sub(server)).unwrap_or(i64::MAX);
        assert_eq!(
            behind, expected,
            "case \"read the whole log\": fragment {number}, received at {server}, must report \
             {expected} ms behind the newest chunk ({newest_server}), got {behind}"
        );
    }

    // The read the rule is about: at the instant the first session's fragment was
    // received, the fragment received AFTER it is still delivered.
    let response = harness
        .get_media(
            stream_name,
            serde_json::json!({
                "StartSelectorType": "SERVER_TIMESTAMP",
                "StartTimestamp": as_epoch_seconds(first_received),
            }),
        )
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case \"SERVER_TIMESTAMP at the first session's instant\": expected 200, got {} ({})",
        response.status().as_u16(),
        error_code(&response)
    );
    let got = delivered(
        "SERVER_TIMESTAMP at the first session's instant",
        response.body(),
        &answered_media,
    );
    let numbers = numbers_of(&got);
    assert_eq!(
        numbers,
        vec!["1".to_string(), "2".to_string()],
        "case \"SERVER_TIMESTAMP at the first session's instant\": every fragment received at \
         or after {first_received} must be delivered, got {numbers:?}"
    );

    // And a read at the instant the MOST RECENTLY received chunk reached the service
    // starts at that chunk, which the log holds at index 0, so it delivers the log whole
    // too: the delivered run can only shrink as the requested instant moves later.
    let later = harness
        .get_media(
            stream_name,
            serde_json::json!({
                "StartSelectorType": "SERVER_TIMESTAMP",
                "StartTimestamp": as_epoch_seconds(newest_server),
            }),
        )
        .await;
    assert_eq!(
        later.status().as_u16(),
        200,
        "case \"SERVER_TIMESTAMP at the newest instant\": expected 200, got {} ({})",
        later.status().as_u16(),
        error_code(&later)
    );
    let later_numbers = numbers_of(&delivered(
        "SERVER_TIMESTAMP at the newest instant",
        later.body(),
        &answered_media,
    ));
    assert_eq!(
        later_numbers, numbers,
        "case \"SERVER_TIMESTAMP at the newest instant\": expected the chunks the read at \
         {first_received} delivered ({numbers:?}), got {later_numbers:?}"
    );
}
