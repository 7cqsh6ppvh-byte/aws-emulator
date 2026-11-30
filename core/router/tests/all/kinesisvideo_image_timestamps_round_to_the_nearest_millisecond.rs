// SPDX-License-Identifier: CC0-1.0

//! WHICH instants `GetImages` samples, and echoes back, for a window a client spells with a
//! sub-millisecond bound.
//!
//! THE RULE UNDER TEST: **a wire timestamp this read plane is handed names the millisecond it
//! is NEAREST to**, so an `ImageSelectorType=PRODUCER_TIMESTAMP` window starting at
//! `StartTimestamp` is sampled at that rounded instant and every `SamplingInterval` after it,
//! and each `Image$TimeStamp` echoes the instant its image was extracted for. A bound is
//! carried as an epoch-seconds number, so the decimal second a client spells arrives as the
//! nearest binary double, whose sub-second nanos can sit just below the exact millisecond:
//! taking the whole milliseconds of those nanos instead of the nearest one would move the
//! whole window — and every instant echoed out of it — one millisecond before the instant the
//! request named, so an exact-equality join against the requested instants would never match.
//!
//! Two crates have to agree for that to hold, so the suite lives here: the Kinesis Video
//! Streams control plane holds the stream the window is read on, the ingest plane's one write
//! is what archives the fragments the window samples, and the archived-media plane is what
//! samples them.
//!
//! The rows differ along what the rule generalises over: WHERE in the millisecond the bound
//! sits (exactly on one, a plain decimal millisecond, six tenths of a millisecond past one,
//! two tenths past one, and a bound whose rounding carries into the next whole second), each
//! read over the same archive. One row is also read PAGED, because the sampling walk is the
//! same walk however many instants a page carries.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as kv_media;

// The archived Matroska document one fragment IS, written by the suite that owns this
// family's container fixture.
use crate::kinesisvideo_clip_muxes_the_ingested_fragments::archived_fragment;

/// The region every call here is signed for.
const REGION: &str = "us-west-2";

/// The address every call arrives on: the loopback form a client on this machine reaches the
/// emulator at.
const AUTHORITY: &str = "127.0.0.1:9297";

/// The whole second the windows under test start in, well in the past so nothing here depends
/// on the wall clock.
const BASE_SECS: i64 = 1_761_000_000;

/// How long each archived fragment plays, in milliseconds — and how far apart they are
/// stamped, so the archive covers the whole span continuously.
const FRAGMENT_DURATION_MILLIS: u64 = 1_000;

/// How many fragments the archive holds, the first stamped one fragment BEFORE [`BASE_SECS`]:
/// enough that every sampled instant of every row is covered by archived media.
const FRAGMENTS: i64 = 7;

/// The sampling interval every row asks for, in milliseconds.
const SAMPLING_INTERVAL_MILLIS: i64 = 1_000;

/// How wide every window under test is, in seconds: with the interval above it holds exactly
/// [`SAMPLES`] instants.
const WINDOW_SECONDS: f64 = 3.4;

/// How many instants each row's window is sampled at.
const SAMPLES: usize = 4;

/// How long the suite keeps looking for a condition the clock owes — far longer than any span
/// this emulator uses, so a loaded host still passes.
const DEADLINE: Duration = Duration::from_secs(30);

/// How long it waits between two looks.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The emulator the suite drives: the control plane, the ingest plane and the archived-media
/// read plane, mounted on ONE engine exactly as the router mounts them, with request
/// authentication off so each call only has to carry a credential scope that parses.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(kvs::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(kv_media::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// What one call answered.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: Value,
}

/// POST one restJson1 call to the emulator's front door.
async fn call(router: &MultiServiceRouter, path: &str, body: &Value) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{AUTHORITY}{path}"))
        .header("host", AUTHORITY)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261124/{REGION}/kinesisvideo/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    Answer {
        status,
        body: serde_json::from_slice(&raw).unwrap_or(Value::Null),
    }
}

/// Create `stream` retaining data and wait until the control plane reports it `ACTIVE`
/// ("CreateStream is an asynchronous operation").
///
/// Waits for the CONDITION, not for a span: it looks again until the status holds, under a
/// deadline far longer than the transition needs.
async fn given_active_stream(router: &MultiServiceRouter, stream: &str) {
    let created = call(
        router,
        "/createStream",
        &json!({
            "StreamName": stream,
            "MediaType": "video/h264",
            "DataRetentionInHours": 24,
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateStream expected HTTP 200, got {created:?}"
    );

    let deadline = Instant::now() + DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let described = call(router, "/describeStream", &json!({"StreamName": stream})).await;
        assert_eq!(
            described.status, 200,
            "DescribeStream expected HTTP 200, got {described:?}"
        );
        let info = described.body["StreamInfo"].clone();
        if info["Status"].as_str() == Some("ACTIVE") {
            return;
        }
        last = info;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("{stream} never reached ACTIVE, last read {last:?}");
}

/// Archive [`FRAGMENTS`] fragments of `stream` through the ingest plane's one write — the
/// write that records a produced fragment on the stream's read planes — the first stamped one
/// fragment before [`BASE_SECS`], so the archive covers every sampled instant continuously.
fn given_archived_media(engine: &Arc<engine::InMemoryEngine>, stream: &str) {
    let state = kv_media::state::service_state(&**engine).expect("the media store");
    let mut store = state.lock();
    for index in 0..FRAGMENTS {
        let at_secs = BASE_SECS - 1 + index;
        let at = SystemTime::UNIX_EPOCH
            + Duration::from_secs(u64::try_from(at_secs).expect("an instant after the epoch"));
        let marker = u8::try_from(index).expect("a small index");
        store
            .ingest_fragment(
                &**engine,
                Some(stream),
                None,
                kv_media::state::ProducedFragment {
                    chunk: archived_fragment(marker),
                    producer_timestamp: at,
                    server_timestamp: at,
                    duration_millis: FRAGMENT_DURATION_MILLIS,
                },
            )
            .unwrap_or_else(|| panic!("a registered stream must take fragment {index}"));
    }
}

/// The sub-second nanoseconds a wire timestamp of `value` epoch seconds carries.
fn sub_second_nanos(value: f64) -> i64 {
    let whole = value.floor();
    ((value - whole) * 1e9) as i64
}

/// The epoch millisecond `value` is NEAREST to — what the rule says the window starts at.
fn nearest_millis(value: f64) -> i64 {
    (value.floor() as i64) * 1000 + (sub_second_nanos(value) + 500_000) / 1_000_000
}

/// The epoch millisecond the whole milliseconds of `value`'s nanos name — what TRUNCATING
/// those nanos would answer, which is a millisecond earlier wherever they do not land on a
/// millisecond boundary.
fn truncated_millis(value: f64) -> i64 {
    (value.floor() as i64) * 1000 + sub_second_nanos(value) / 1_000_000
}

/// `GetImages` over the window starting at `start` epoch seconds, as `extra` adds to the
/// request (a page size, a page token).
async fn get_images(
    router: &MultiServiceRouter,
    stream: &str,
    start: f64,
    extra: &[(&str, Value)],
) -> Answer {
    let mut body = json!({
        "StreamName": stream,
        "ImageSelectorType": "PRODUCER_TIMESTAMP",
        "StartTimestamp": start,
        "EndTimestamp": start + WINDOW_SECONDS,
        "SamplingInterval": SAMPLING_INTERVAL_MILLIS,
        "Format": "JPEG",
    });
    for (member, value) in extra {
        body[*member] = value.clone();
    }
    call(router, "/getImages", &body).await
}

/// The `Image$TimeStamp` of every image an answer carries, in the order it carries them, in
/// epoch milliseconds.
fn stamps(case: &str, answered: &Answer) -> Vec<i64> {
    assert_eq!(
        answered.status, 200,
        "case {case:?}: GetImages expected HTTP 200, got {answered:?}"
    );
    answered.body["Images"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|image| {
            let seconds = image["TimeStamp"].as_f64().unwrap_or_else(|| {
                panic!("case {case:?}: an image states no TimeStamp in {answered:?}")
            });
            (seconds * 1000.0).round() as i64
        })
        .collect()
}

/// One row of the window table: the case, and the sub-second part the row's `StartTimestamp`
/// carries past [`BASE_SECS`].
struct Window {
    case: &'static str,
    fraction: f64,
}

/// The rows: where in the millisecond the requested bound sits. The fourth row is six tenths
/// of a millisecond past one, so the nearest millisecond and the truncated one differ by
/// construction whatever the binary double for it is; the last row's rounding carries out of
/// the second it was spelled in.
fn windows() -> Vec<Window> {
    vec![
        Window {
            case: "a bound exactly on a whole second",
            fraction: 0.0,
        },
        Window {
            case: "a bound on a plain decimal millisecond",
            fraction: 0.419,
        },
        Window {
            case: "a bound two tenths of a millisecond past one",
            fraction: 0.4192,
        },
        Window {
            case: "a bound six tenths of a millisecond past one",
            fraction: 0.4196,
        },
        Window {
            case: "a bound whose rounding carries into the next second",
            fraction: 0.9996,
        },
    ]
}

#[tokio::test]
async fn every_sampled_instant_runs_from_the_nearest_millisecond_of_the_requested_bound() {
    let (router, engine) = emulator();
    let stream = "sampled-instants";
    given_active_stream(&router, stream).await;
    given_archived_media(&engine, stream);

    // The rows are a table over where in the millisecond the bound sits; at least one of them
    // is a bound whose nearest millisecond is NOT the one truncating its nanos would name, so
    // the table tells the two apart.
    let mut rows_that_tell_them_apart = 0usize;
    for row in windows() {
        let start = BASE_SECS as f64 + row.fraction;
        let first = nearest_millis(start);
        if truncated_millis(start) != first {
            rows_that_tell_them_apart += 1;
        }
        let expected: Vec<i64> = (0..SAMPLES)
            .map(|at| first + SAMPLING_INTERVAL_MILLIS * at as i64)
            .collect();

        let answered = get_images(&router, stream, start, &[]).await;
        let answered_stamps = stamps(row.case, &answered);
        assert_eq!(
            answered_stamps, expected,
            "case {:?}: expected one image per {SAMPLING_INTERVAL_MILLIS} ms from the nearest \
             millisecond of {start}, {expected:?}, got {answered_stamps:?}",
            row.case
        );
    }
    assert!(
        rows_that_tell_them_apart > 0,
        "the table must hold at least one bound whose nearest millisecond is not the \
         millisecond truncating its nanos names, got {rows_that_tell_them_apart}"
    );
}

#[tokio::test]
async fn the_pages_of_a_window_hold_exactly_the_instants_the_unpaged_read_holds() {
    let (router, engine) = emulator();
    let stream = "paged-instants";
    given_active_stream(&router, stream).await;
    given_archived_media(&engine, stream);

    // A bound off the millisecond boundary, so the paged walk starts from the same rounded
    // instant the unpaged one does.
    let start = BASE_SECS as f64 + 0.4196;
    let unpaged = stamps("unpaged", &get_images(&router, stream, start, &[]).await);
    assert_eq!(
        unpaged.len(),
        SAMPLES,
        "the unpaged read must hold {SAMPLES} instants, got {unpaged:?}"
    );

    let mut paged: Vec<i64> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..SAMPLES + 1 {
        let case = format!("page {page}");
        let mut extra = vec![("MaxResults", json!(2))];
        if let Some(carried) = &token {
            extra.push(("NextToken", json!(carried)));
        }
        let answered = get_images(&router, stream, start, &extra).await;
        paged.extend(stamps(&case, &answered));
        token = answered.body["NextToken"].as_str().map(ToString::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        token, None,
        "the paged read must have been exhausted, got a further token {token:?}"
    );
    assert_eq!(
        paged, unpaged,
        "case \"paged\": the pages together must hold exactly the unpaged instants once each, \
         in order, expected {unpaged:?}, got {paged:?}"
    );
}
