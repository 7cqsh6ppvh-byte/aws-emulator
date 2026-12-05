// SPDX-License-Identifier: CC0-1.0

//! `GetMedia`'s `NOW` start selector over a log whose index order is NOT the order the
//! service received its fragments in.
//!
//! The rule under test, one level above any single call:
//!
//! > `NOW` starts the session with the chunk the service received most recently — the
//! > fragment carrying the GREATEST server timestamp the log holds, whatever index the
//! > log's own (capture) order puts it at — resolved like any other cursor a stamp names:
//! > the session's run begins at the lowest index of the fragments carrying that stamp and
//! > runs contiguously to the end of the log, so the chunk that IS the latest chunk on the
//! > stream reports no milliseconds behind it
//! > (`StartSelector$StartSelectorType`: "NOW - Start with the latest chunk on the
//! > stream."; `GetMediaOutput$Payload`'s `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW`: "how far
//! > behind the chunk returned in the response is from the latest chunk on the stream").
//! > It is therefore the same cursor a `SERVER_TIMESTAMP` read at that instant resolves,
//! > and that run is answered in the order this operation documents for the stream it
//! > returns: by fragment number.
//!
//! The rows span what the rule generalises over: how much media the log holds (none, one
//! chunk, two, three), WHERE the chunk received most recently sits in the log's capture
//! order (at its end — the plain append an in-order producer makes, at its start, in its
//! middle, and with the whole receive order reversed), and whether the greatest server
//! stamp is carried by one fragment or SHARED by two (which one `/putMedia` session, that
//! stamps every fragment it takes with one server instant, produces).
//!
//! The last case drives the same rule through the real ingest plane: a reconnecting
//! producer session whose capture instants fall inside the span the log already covers,
//! whose fragment is therefore taken into the log ahead of the one received before it.

use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;

use crate::control_plane_stream_reads::{error_code, status, Harness};
use crate::get_media::split_payload;
use crate::put_media_ingest::{cluster, ingest_headers, Container};

/// The epoch instant every stamp in this suite is laid out from, on a whole second so an
/// instant sent as epoch seconds is exact.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// The address every request in this suite arrives on: this emulator's own data endpoint
/// host, the one the harness beside it reads streams at.
const HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The framing tags this suite reads (`GetMediaOutput$Payload`).
const FRAGMENT_NUMBER_TAG: &str = "AWS_KINESISVIDEO_FRAGMENT_NUMBER";
const SERVER_TIMESTAMP_TAG: &str = "AWS_KINESISVIDEO_SERVER_TIMESTAMP";
const MILLIS_BEHIND_NOW_TAG: &str = "AWS_KINESISVIDEO_MILLIS_BEHIND_NOW";

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// An epoch-millisecond instant as the epoch-seconds number restJson1 binds a timestamp
/// from. Every instant this suite sends is a whole second, which an `f64` carries exactly.
fn as_epoch_seconds(millis: u64) -> serde_json::Value {
    serde_json::json!(millis as f64 / 1000.0)
}

/// The media bytes of the fragment the ingest stored under `number`: distinct per
/// fragment, so a payload that served the wrong chunk cannot pass.
fn chunk_bytes(number: usize) -> Vec<u8> {
    format!("now-fragment-{number:05}-media").into_bytes()
}

/// The slices [`split_payload`] takes, over media this suite built as owned buffers.
fn as_slices(media: &[Vec<u8>]) -> Vec<&[u8]> {
    media.iter().map(Vec::as_slice).collect()
}

/// `StartSelector` for a `NOW` read.
fn now() -> serde_json::Value {
    serde_json::json!({ "StartSelectorType": "NOW" })
}

/// Produce one fragment to `stream` through the ingest plane's own state writer — the one
/// write that takes a fragment in CAPTURE order — stamped with the capture instant
/// `producer_offset` and the receive instant `server_offset` milliseconds after
/// [`BASE_MILLIS`], and answer the fragment number it minted.
fn produce(
    harness: &Harness,
    case: &str,
    stream: &str,
    number: usize,
    producer_offset: u64,
    server_offset: u64,
) -> String {
    let state = media::state::service_state(&*harness.engine).expect("the media store");
    let mut store = state.lock();
    let minted = store
        .ingest_fragment(
            &*harness.engine,
            Some(stream),
            None,
            media::state::ProducedFragment {
                chunk: chunk_bytes(number),
                producer_timestamp: at(BASE_MILLIS + producer_offset),
                server_timestamp: at(BASE_MILLIS + server_offset),
                duration_millis: 1_000,
            },
        )
        .unwrap_or_else(|| panic!("case {case:?}: a registered stream must take media"));
    assert_eq!(
        minted,
        number.to_string(),
        "case {case:?}: fragment numbers are minted in receive order, got {minted:?}"
    );
    minted
}

/// The chunks this service's media log holds for the stream `arn` names, in log order.
fn stored_chunks(harness: &Harness, arn: &str) -> Vec<Vec<u8>> {
    let state = media::state::service_state(&*harness.engine).expect("the media store");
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

/// One chunk's framing, as this suite reads it.
#[derive(Debug, Clone)]
struct Framing {
    number: String,
    server_millis: u64,
    millis_behind_now: i64,
}

/// The framing of every chunk a payload delivered, given the media bytes the expected
/// chunks hold.
fn delivered(case: &str, payload: &[u8], expected_media: &[Vec<u8>]) -> Vec<Framing> {
    split_payload(case, payload, &as_slices(expected_media))
        .iter()
        .map(|chunk| Framing {
            number: chunk.tag(FRAGMENT_NUMBER_TAG),
            server_millis: chunk.tag(SERVER_TIMESTAMP_TAG).parse().unwrap_or_default(),
            millis_behind_now: chunk.tag(MILLIS_BEHIND_NOW_TAG).parse().unwrap_or_default(),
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

/// One row of the table: the fragments the producer wrote, in the order the service
/// RECEIVED them, and the chunks a `NOW` read must then deliver.
#[derive(Clone, Debug)]
struct Row {
    case: &'static str,
    /// `(capture offset, receive offset)` in milliseconds after [`BASE_MILLIS`], one per
    /// fragment, in receive order — so the fragment numbers the writes mint are 1, 2, 3 …
    /// down this list, while the log holds them in capture order.
    received: &'static [(u64, u64)],
    /// The fragment numbers the `NOW` read must deliver, in the order the payload carries
    /// them — by fragment number — written out per row rather than computed, so the table
    /// is its own oracle.
    delivered: &'static [usize],
}

/// The rows: the chunk received most recently sits at every place the log's capture order
/// can put it, over logs of different lengths and with the newest receive instant held by
/// one fragment or two.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a log that holds nothing",
            received: &[],
            delivered: &[],
        },
        Row {
            case: "one chunk, which is the latest chunk there is",
            received: &[(10_000, 10_000)],
            delivered: &[1],
        },
        Row {
            case: "capture order and receive order agree, so the latest chunk is the last",
            received: &[(10_000, 10_000), (20_000, 20_000), (30_000, 30_000)],
            delivered: &[3],
        },
        Row {
            case: "the chunk received last was captured before everything held",
            received: &[(20_000, 10_000), (10_000, 20_000)],
            delivered: &[1, 2],
        },
        Row {
            case: "the chunk received last was captured between two chunks held",
            received: &[(10_000, 10_000), (30_000, 20_000), (20_000, 30_000)],
            delivered: &[2, 3],
        },
        Row {
            case: "receive order is the reverse of capture order",
            received: &[(30_000, 10_000), (20_000, 20_000), (10_000, 30_000)],
            delivered: &[1, 2, 3],
        },
        Row {
            case: "two chunks share the newest receive instant, as one ingest session stamps them",
            received: &[(10_000, 10_000), (30_000, 20_000), (20_000, 20_000)],
            delivered: &[2, 3],
        },
    ]
}

/// RULE: a `NOW` read's session covers the chunk the service received most recently — the
/// greatest server timestamp the log carries, at whatever index capture order puts it — and
/// the run of the log from there, answered in fragment-number order, so the chunk that IS
/// the latest chunk on the stream reports no milliseconds behind it. The same cursor a
/// `SERVER_TIMESTAMP` read at that instant resolves.
#[tokio::test]
async fn now_starts_at_the_chunk_the_service_received_most_recently() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let harness = Harness::new();
        let name = format!("now-cursor-probe-{index}");
        harness.create_stream(&name).await;
        let addressing = serde_json::json!({ "StreamName": name });

        for (number, (producer_offset, receive_offset)) in row.received.iter().enumerate() {
            produce(
                &harness,
                case,
                &name,
                number + 1,
                *producer_offset,
                *receive_offset,
            );
        }

        let response = harness.get_media(&addressing, now()).await;
        assert_eq!(
            status(&response),
            200,
            "case {case:?}: the NOW read expected HTTP 200, got {} ({})",
            status(&response),
            error_code(&response)
        );

        if row.delivered.is_empty() {
            assert!(
                response.body().is_empty(),
                "case {case:?}: a log with no chunk at all has no latest chunk, so the \
                 payload must be empty, got {} byte(s)",
                response.body().len()
            );
            continue;
        }

        let expected_media: Vec<Vec<u8>> = row.delivered.iter().copied().map(chunk_bytes).collect();
        let expected_numbers: Vec<String> =
            row.delivered.iter().map(|number| number.to_string()).collect();
        let got = delivered(case, response.body(), &expected_media);
        let numbers = numbers_of(&got);
        assert_eq!(
            numbers, expected_numbers,
            "case {case:?}: expected the chunks {expected_numbers:?}, got {numbers:?}"
        );

        // The instant the chunk received most recently reached the service, taken from the
        // row's own receive offsets.
        let newest_receive = row
            .received
            .iter()
            .map(|(_, receive_offset)| *receive_offset)
            .max()
            .unwrap_or_default();
        // The chunk that IS the latest chunk on the stream reports no milliseconds behind
        // it, and the payload answers the run by fragment number, so that chunk — minted
        // when the service received it, after every other chunk of this run — is the last
        // one the payload carries.
        let latest = got.last().expect("a delivered chunk");
        assert_eq!(
            latest.server_millis,
            BASE_MILLIS + newest_receive,
            "case {case:?}: the session must carry the chunk received most recently \
             (at {}) as its highest-numbered chunk, got fragment {} received at {}",
            BASE_MILLIS + newest_receive,
            latest.number,
            latest.server_millis
        );
        assert_eq!(
            latest.millis_behind_now, 0,
            "case {case:?}: the chunk received most recently IS the latest chunk on the \
             stream, so it must report 0 ms behind it, got {}",
            latest.millis_behind_now
        );
        // And every chunk the session carries reports its own distance from that instant.
        for framing in &got {
            let expected = i64::try_from((BASE_MILLIS + newest_receive) - framing.server_millis)
                .unwrap_or(i64::MAX);
            assert_eq!(
                framing.millis_behind_now, expected,
                "case {case:?}: fragment {}, received at {}, must report {expected} ms behind \
                 the latest chunk, got {}",
                framing.number, framing.server_millis, framing.millis_behind_now
            );
        }

        // One cursor rule, two spellings: `NOW` names the instant the latest chunk reached
        // the service, so a `SERVER_TIMESTAMP` read at that instant starts in the same
        // place.
        let by_stamp = harness
            .get_media(
                &addressing,
                serde_json::json!({
                    "StartSelectorType": "SERVER_TIMESTAMP",
                    "StartTimestamp": as_epoch_seconds(BASE_MILLIS + newest_receive),
                }),
            )
            .await;
        assert_eq!(
            status(&by_stamp),
            200,
            "case {case:?}: the SERVER_TIMESTAMP read expected HTTP 200, got {} ({})",
            status(&by_stamp),
            error_code(&by_stamp)
        );
        let by_stamp_numbers = numbers_of(&delivered(case, by_stamp.body(), &expected_media));
        assert_eq!(
            by_stamp_numbers, expected_numbers,
            "case {case:?}: a SERVER_TIMESTAMP read at the newest receive instant must start \
             where NOW does ({expected_numbers:?}), got {by_stamp_numbers:?}"
        );
    }
}

/// POST one ingest session at this emulator's data endpoint: the headers a producer sends
/// and the container as the body.
async fn put_media(
    harness: &Harness,
    headers: &[(&'static str, String)],
    body: Vec<u8>,
) -> http::Response<Bytes> {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{HOST}/putMedia"))
        .header("host", HOST)
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261202/us-east-1/kinesisvideo/\
             aws4_request, SignedHeaders=host, Signature=0000",
        );
    for (name, value) in headers {
        request = request.header(*name, value.clone());
    }
    harness
        .router
        .dispatch(
            request
                .body(Bytes::from(body))
                .expect("a well-formed request"),
        )
        .await
}

/// RULE, through the real ingest plane: a reconnecting producer session may name capture
/// instants an earlier session already covered, so the fragment the service received LAST
/// can sit at a lower index than one it received earlier — and a `NOW` read still covers
/// that last-received chunk, which reports 0 ms behind the latest chunk on the stream,
/// with the run answered in fragment-number order.
#[tokio::test]
async fn now_starts_at_the_chunk_a_reconnecting_producer_sent_last() {
    let harness = Harness::new();
    let name = "now-after-a-reconnecting-producer";
    let arn = harness.create_stream(name).await;

    // One baseline for both sessions, so the second session's single Cluster is captured
    // ten seconds BEFORE the first session's — which the ingest plane accepts, because a
    // new connection states its own baseline.
    let producer_start = at(BASE_MILLIS);
    for (case, timecode, marker) in [
        ("the first session, captured later", 20_000u64, 0xA1u8),
        ("the second session, captured earlier", 10_000, 0xB2),
    ] {
        let response = put_media(
            &harness,
            &ingest_headers(
                ("x-amzn-stream-name", name.to_string()),
                "RELATIVE",
                producer_start,
            ),
            Container::of(vec![cluster(timecode, 2, 33, marker)]).bytes(),
        )
        .await;
        assert_eq!(
            status(&response),
            200,
            "case {case:?}: expected HTTP 200, got {} ({}) {:?}",
            status(&response),
            error_code(&response),
            String::from_utf8_lossy(response.body())
        );
    }

    // The log the two sessions left, in its own (capture) order: the fragment received
    // last was captured first, so it is the one at index 0 — and the payload answers that
    // run in fragment-number order, so its chunks come the other way round.
    let held = stored_chunks(&harness, &arn);
    assert_eq!(
        held.len(),
        2,
        "case \"two producer sessions\": expected two persisted fragments, got {}",
        held.len()
    );
    let answered_media: Vec<Vec<u8>> = held.iter().rev().cloned().collect();

    let response = harness
        .get_media(&serde_json::json!({ "StreamName": name }), now())
        .await;
    assert_eq!(
        status(&response),
        200,
        "case \"NOW after the reconnecting session\": expected HTTP 200, got {} ({})",
        status(&response),
        error_code(&response)
    );
    let got = delivered(
        "NOW after the reconnecting session",
        response.body(),
        &answered_media,
    );
    let numbers = numbers_of(&got);
    assert_eq!(
        numbers,
        vec!["1".to_string(), "2".to_string()],
        "case \"NOW after the reconnecting session\": the session must cover the fragment \
         the service received last (2) and the run of the log from it, answered in \
         fragment-number order, got {numbers:?}"
    );
    let newest_received = got
        .iter()
        .map(|framing| framing.server_millis)
        .max()
        .unwrap_or_default();
    let latest = got.last().expect("a delivered chunk");
    assert_eq!(
        latest.server_millis, newest_received,
        "case \"NOW after the reconnecting session\": the chunk the service received most \
         recently (at {newest_received}) carries the stream's newest fragment number, so it \
         is the last chunk the payload carries, got fragment {} received at {}",
        latest.number, latest.server_millis
    );
    assert_eq!(
        latest.millis_behind_now, 0,
        "case \"NOW after the reconnecting session\": the chunk received most recently IS \
         the latest chunk on the stream, so it must report 0 ms behind it, got {}",
        latest.millis_behind_now
    );
}
