// SPDX-License-Identifier: CC0-1.0

//! The per-stream rate `GetMedia` publishes for itself, end to end over HTTP.
//!
//! The rule under test, one level above any single burst:
//!
//! > A `GetMedia` read is metered against the rate this operation publishes for the stream it
//! > addresses — "A client can call `GetMedia` up to five times per second per stream" — so a
//! > stream serves a second's worth of calls at once and refuses the reads past it with the
//! > modelled class declared for exceeded client calls (`ClientLimitExceededException`, HTTP
//! > 400) and that class's own sentence, serving no media; the capacity is accounted on the
//! > STREAM, so another stream serves while that one is saturated and both identifier forms
//! > of one stream are metered; and a refused read spends nothing and moves nothing, so the
//! > identical read is served again, with the identical payload, once the rate has refilled.
//!
//! The rows span what the rule generalises over: which selector the reads name, whether the
//! stream holds media at all, how large the burst is, and which of the two identifiers
//! addresses the stream. The suite never asserts on elapsed time: where it waits for the rate
//! to refill it looks again for the CONDITION under a generous deadline, and every burst is
//! sized so that the capacity the rate could refill while it runs cannot serve it whole.
//!
//! The figures come from the operation's own documentation — `smithy_query(query="doc",
//! shape="GetMedia", model_path="services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/smithy-model/com-amazonaws-kinesisvideomedia-awsacuityinletservice.json")`
//! — and the sentences from the two classes' own — `smithy_query(query="doc",
//! shape="ClientLimitExceededException")` and `smithy_query(query="doc",
//! shape="ConnectionLimitExceededException")` — written out here rather than read off the
//! crate's constants, so the wording itself is what these cases pin.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as control_plane;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;
use smithy_server_runtime::MultiServiceRouter;

use crate::get_media::split_payload;

/// The signing region every request in this suite uses.
const REGION: &str = "us-east-1";

/// The calls one stream serves per second: "A client can call `GetMedia` up to five times per
/// second per stream".
const PUBLISHED_CALLS_PER_SECOND: usize = 5;

/// The two modelled throttling classes a read of one stream can be refused with, and the
/// status both carry.
const CLIENT_LIMIT_EXCEEDED: &str = "ClientLimitExceededException";
const CONNECTION_LIMIT_EXCEEDED: &str = "ConnectionLimitExceededException";
const THROTTLED_STATUS: u16 = 400;

/// The sentence the call-rate class carries.
const CLIENT_LIMIT_SENTENCE: &str = "Kinesis Video Streams has throttled the request because \
                                     you have exceeded the limit of allowed client calls. Try \
                                     making the call later.";

/// The sentence the connection class carries.
const CONNECTION_LIMIT_SENTENCE: &str = "Kinesis Video Streams has throttled the request \
                                         because you have exceeded the limit of allowed \
                                         client connections.";

/// The tag name every chunk a served read carries in its Matroska framing, so a body holding
/// none of it served no chunk.
const MKV_TAG_MARKER: &[u8] = b"AWS_KINESISVIDEO_";

/// The epoch instant the seeded capture instants are laid out from, on a whole second.
const BASE_MILLIS: u64 = 1_762_000_000_000;

/// How long this suite waits between two looks at a stream whose rate refused the last read,
/// and how long it keeps looking: short against the published rate, and a deadline far longer
/// than that rate needs to refill, so a loaded host cannot turn a served read into a failure.
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);
const POLL_DEADLINE: Duration = Duration::from_secs(60);

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// A router carrying this service and the Kinesis Video Streams control plane over one shared
/// engine: the control plane is what CREATES the streams this data plane reads.
fn router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.register_service(control_plane::EmulatedService::new(Arc::clone(engine)));
    router.register_service(media::EmulatedService::new(Arc::clone(engine)));
    router
}

/// A signed-looking `POST <path>`; no authenticator is registered, so the signature itself is
/// not checked and the credential is read for the routing key its scope names.
fn signed_request(path: &str, body: &Value) -> http::Request<Bytes> {
    http::Request::builder()
        .method("POST")
        .uri(path)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261205/{REGION}/kinesisvideo/\
                 aws4_request, SignedHeaders=host;x-amz-date, Signature=0000"
            ),
        )
        .header("content-type", "application/json")
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid request")
}

async fn post(router: &MultiServiceRouter, path: &str, body: &Value) -> http::Response<Bytes> {
    router.dispatch(signed_request(path, body)).await
}

fn status(response: &http::Response<Bytes>) -> u16 {
    response.status().as_u16()
}

fn error_code(response: &http::Response<Bytes>) -> String {
    response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

fn message(response: &http::Response<Bytes>) -> String {
    serde_json::from_slice::<Value>(response.body())
        .ok()
        .as_ref()
        .and_then(|body| {
            body.get("Message")
                .or_else(|| body.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

/// Create `stream_name` on the control plane and answer the `StreamARN` it minted.
async fn create_stream(router: &MultiServiceRouter, stream_name: &str) -> String {
    let response = post(router, "/createStream", &json!({ "StreamName": stream_name })).await;
    assert_eq!(
        status(&response),
        200,
        "setup {stream_name:?}: expected the create to be served, got {} ({})",
        status(&response),
        error_code(&response)
    );
    serde_json::from_slice::<Value>(response.body())
        .ok()
        .and_then(|body| {
            body.get("StreamARN")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| panic!("setup {stream_name:?}: the create reported no StreamARN"))
}

/// Create `stream_name` and seed `chunks` fragments of media into this service's log for it,
/// answering the stream's ARN and the chunk bytes each fragment holds.
async fn seeded_stream(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stream_name: &str,
    chunks: usize,
) -> (String, Vec<Vec<u8>>) {
    let arn = create_stream(router, stream_name).await;
    let state = media::state::service_state(&**engine).expect("the media store");
    let mut store = state.lock();
    let media_bytes: Vec<Vec<u8>> = (0..chunks)
        .map(|index| {
            let chunk = format!("chunk-{index}-of-{stream_name}").into_bytes();
            store
                .put_fragment(
                    &**engine,
                    Some(stream_name),
                    None,
                    chunk.clone(),
                    at(BASE_MILLIS + (index as u64) * 1_000),
                    at(BASE_MILLIS + (index as u64) * 1_000 + 100),
                )
                .expect("the created stream accepts produced media");
            chunk
        })
        .collect();
    (arn, media_bytes)
}

/// One `GetMedia`, with no look-again: the answer the stream's rate gave this read.
async fn read_once(
    router: &MultiServiceRouter,
    addressing: &Value,
    selector: &Value,
) -> http::Response<Bytes> {
    let mut body = addressing.as_object().cloned().unwrap_or_default();
    body.insert("StartSelector".to_string(), selector.clone());
    post(router, "/getMedia", &Value::Object(body)).await
}

/// Whether `response` is one of the two modelled throttling refusals, worded as that class
/// words it.
fn throttled_with_its_own_sentence(case: &str, response: &http::Response<Bytes>) -> bool {
    let code = error_code(response);
    let says = match code.as_str() {
        CLIENT_LIMIT_EXCEEDED => CLIENT_LIMIT_SENTENCE,
        CONNECTION_LIMIT_EXCEEDED => CONNECTION_LIMIT_SENTENCE,
        _ => return false,
    };
    assert_eq!(
        status(response),
        THROTTLED_STATUS,
        "case {case:?}: expected {code} answered {THROTTLED_STATUS}, got {}",
        status(response)
    );
    assert_eq!(
        message(response),
        says,
        "case {case:?}: expected the {code} sentence, got {:?}",
        message(response)
    );
    true
}

/// The same read, looked at again until the stream's rate serves it or [`POLL_DEADLINE`]
/// passes: waiting for the CONDITION the refill is, never for a measured duration.
async fn read_once_the_rate_refills(
    case: &str,
    router: &MultiServiceRouter,
    addressing: &Value,
    selector: &Value,
) -> http::Response<Bytes> {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let response = read_once(router, addressing, selector).await;
        if status(&response) == 200 {
            return response;
        }
        assert!(
            throttled_with_its_own_sentence(case, &response)
                && std::time::Instant::now() < deadline,
            "case {case:?}: expected the identical read to be served once the rate refilled, \
             got {} ({}) {:?}",
            status(&response),
            error_code(&response),
            message(&response)
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// Assert that `response` is the modelled refusal of a read past the stream's published call
/// rate: that class, its status, its own sentence, and no media.
fn assert_past_the_call_rate(case: &str, response: &http::Response<Bytes>) {
    assert_eq!(
        error_code(response),
        CLIENT_LIMIT_EXCEEDED,
        "case {case:?}: expected {CLIENT_LIMIT_EXCEEDED} with {THROTTLED_STATUS}, got {} ({}) \
         {:?}",
        status(response),
        error_code(response),
        message(response)
    );
    assert!(
        throttled_with_its_own_sentence(case, response),
        "case {case:?}: expected the class's own sentence, got {:?}",
        message(response)
    );
    let body = response.body().as_ref();
    assert!(
        !body
            .windows(MKV_TAG_MARKER.len())
            .any(|window| window == MKV_TAG_MARKER),
        "case {case:?}: a throttled read must serve no media, got a body carrying chunk \
         framing: {body:?}"
    );
}

/// One row of the burst table: what the reads name, what the stream holds, and how many reads
/// the burst fires.
struct Burst {
    case: &'static str,
    /// How many fragments the stream holds when the burst reads it.
    fragments: usize,
    /// The `StartSelector` every read of the burst carries.
    selector: Value,
    /// How many reads the burst fires at the one stream. Far more than the published
    /// capacity, so the rate cannot refill enough to serve the burst whole on any host.
    reads: usize,
    /// Whether the burst addresses the stream by its ARN rather than by its name.
    by_arn: bool,
}

/// RULE: a stream serves the published calls per second and refuses the reads past them with
/// the modelled call-rate class and that class's own sentence, serving no media; the capacity
/// is the STREAM's, so a stream the burst never read serves straight away; and a refused read
/// moves nothing, so the identical read is served again with the identical payload once the
/// rate has refilled.
#[tokio::test]
async fn a_burst_past_the_published_rate_is_refused_and_the_stream_serves_again() {
    // Rows differ along the selector the reads name, whether the stream holds media at all,
    // the size of the burst, and which identifier addresses the stream — none of which the
    // published rate depends on.
    let rows = [
        Burst {
            case: "a burst of forty EARLIEST reads of a seeded stream",
            fragments: 3,
            selector: json!({ "StartSelectorType": "EARLIEST" }),
            reads: 40,
            by_arn: false,
        },
        Burst {
            case: "a burst of twenty NOW reads of a seeded stream",
            fragments: 3,
            selector: json!({ "StartSelectorType": "NOW" }),
            reads: 20,
            by_arn: false,
        },
        Burst {
            case: "a burst addressing the stream by its ARN",
            fragments: 2,
            selector: json!({ "StartSelectorType": "EARLIEST" }),
            reads: 25,
            by_arn: true,
        },
        Burst {
            case: "a burst reading a created stream nothing has been produced to",
            fragments: 0,
            selector: json!({ "StartSelectorType": "EARLIEST" }),
            reads: 30,
            by_arn: false,
        },
        Burst {
            case: "a burst starting after the first fragment",
            fragments: 4,
            selector: json!({
                "StartSelectorType": "FRAGMENT_NUMBER",
                "AfterFragmentNumber": "1",
            }),
            reads: 30,
            by_arn: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = router(&engine);
        let stream_name = format!("rate-{index}");
        let (arn, chunks) = seeded_stream(&router, &engine, &stream_name, row.fragments).await;
        // The stream this burst never reads, which is what shows the capacity is the
        // stream's own.
        let untouched = format!("rate-untouched-{index}");
        let (_, untouched_chunks) = seeded_stream(&router, &engine, &untouched, 1).await;

        let addressing = if row.by_arn {
            json!({ "StreamARN": arn })
        } else {
            json!({ "StreamName": stream_name })
        };
        // The chunks a served read of this row must deliver, which is also what the read
        // served after the throttle must deliver again.
        let expected: Vec<Vec<u8>> = match row.selector["StartSelectorType"].as_str() {
            Some("NOW") => chunks.last().cloned().into_iter().collect(),
            Some("FRAGMENT_NUMBER") => chunks.iter().skip(1).cloned().collect(),
            _ => chunks.clone(),
        };
        let expected_slices: Vec<&[u8]> = expected.iter().map(Vec::as_slice).collect();

        let mut served = 0usize;
        let mut refused = 0usize;
        for read in 0..row.reads {
            let response = read_once(&router, &addressing, &row.selector).await;
            if status(&response) == 200 {
                served += 1;
                split_payload(
                    &format!("{case}: read {read}"),
                    response.body(),
                    &expected_slices,
                );
                continue;
            }
            refused += 1;
            assert_past_the_call_rate(&format!("{case}: read {read}"), &response);
        }
        // A stream nothing has read holds a second's worth of the published rate, so at
        // least that many are served; a burst far past it cannot be served whole.
        assert!(
            served >= PUBLISHED_CALLS_PER_SECOND,
            "case {case:?}: expected at least the {PUBLISHED_CALLS_PER_SECOND} calls a second \
             the stream serves, got {served} served and {refused} refused"
        );
        assert!(
            refused > 0,
            "case {case:?}: expected a burst of {} at one stream to be partly refused, got \
             {served} served and {refused} refused",
            row.reads
        );

        // The capacity is the STREAM's: the stream the burst never addressed has spent none
        // of its own, so it serves its own media straight away.
        let other = read_once(
            &router,
            &json!({ "StreamName": untouched }),
            &json!({ "StartSelectorType": "EARLIEST" }),
        )
        .await;
        assert_eq!(
            status(&other),
            200,
            "case {case:?}: expected a stream the burst never read to be served while this \
             one is saturated, got {} ({})",
            status(&other),
            error_code(&other)
        );
        let untouched_slices: Vec<&[u8]> = untouched_chunks.iter().map(Vec::as_slice).collect();
        split_payload(
            &format!("{case}: the stream the burst never read"),
            other.body(),
            &untouched_slices,
        );

        // And the identical read is served again once the rate has refilled, with the
        // identical payload: a refused read spent nothing and moved nothing.
        let again = read_once_the_rate_refills(case, &router, &addressing, &row.selector).await;
        split_payload(
            &format!("{case}: the read served after the throttle"),
            again.body(),
            &expected_slices,
        );
    }
}

/// RULE: a stream is metered whichever identifier addresses it, because the rate is accounted
/// on the stream's one identity: a burst alternating the two forms is partly served and partly
/// refused in BOTH of them, with the modelled class, and each form serves that stream's own
/// payload again once the rate has refilled — while another stream, read by either form, is
/// unaffected.
#[tokio::test]
async fn both_identifier_forms_of_one_stream_are_metered() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router(&engine);
    let stream_name = "rate-one-identity";
    let (arn, chunks) = seeded_stream(&router, &engine, stream_name, 2).await;
    let expected: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
    let earliest = json!({ "StartSelectorType": "EARLIEST" });
    let by_name = json!({ "StreamName": stream_name });
    let by_arn = json!({ "StreamARN": arn });

    // A burst alternating the two forms, far past the published capacity of one stream.
    let mut served = 0usize;
    let mut refused_by: Vec<(&str, usize)> = vec![("StreamName", 0), ("StreamARN", 0)];
    for read in 0..60 {
        let form = read % 2;
        let addressing = if form == 0 { &by_name } else { &by_arn };
        let response = read_once(&router, addressing, &earliest).await;
        if status(&response) == 200 {
            served += 1;
            split_payload(
                &format!("read {read} of the alternating burst"),
                response.body(),
                &expected,
            );
            continue;
        }
        assert_past_the_call_rate(
            &format!("read {read} of the alternating burst"),
            &response,
        );
        refused_by[form].1 += 1;
    }
    assert!(
        served >= PUBLISHED_CALLS_PER_SECOND,
        "case \"an alternating burst\": expected at least the {PUBLISHED_CALLS_PER_SECOND} \
         calls a second the stream serves, got {served} served"
    );
    for (form, refused) in &refused_by {
        assert!(
            *refused > 0,
            "case \"an alternating burst\": expected the reads naming {form} to be metered \
             too, got none of them refused ({served} served in all)"
        );
    }

    // Another stream is another capacity, by either form.
    let (other_arn, other_chunks) =
        seeded_stream(&router, &engine, "rate-other-identity", 1).await;
    let other_expected: Vec<&[u8]> = other_chunks.iter().map(Vec::as_slice).collect();
    for (case, addressing) in [
        (
            "another stream by name",
            json!({ "StreamName": "rate-other-identity" }),
        ),
        ("another stream by ARN", json!({ "StreamARN": other_arn })),
    ] {
        let response = read_once(&router, &addressing, &earliest).await;
        assert_eq!(
            status(&response),
            200,
            "case {case:?}: expected it served while the first stream is saturated, got {} ({})",
            status(&response),
            error_code(&response)
        );
        split_payload(case, response.body(), &other_expected);
    }

    // And the saturated stream serves either form again once the rate has refilled.
    for (case, addressing) in [
        ("the saturated stream by name", by_name.clone()),
        ("the saturated stream by ARN", by_arn.clone()),
    ] {
        let again = read_once_the_rate_refills(case, &router, &addressing, &earliest).await;
        split_payload(case, again.body(), &expected);
    }
}

/// RULE: every answer a read of one stream gets is either the session it asked for or one of
/// the two modelled throttling classes, with that class's status and its own sentence —
/// including the reads this endpoint is answering TOGETHER, which are the connections to the
/// stream open together. No other code and no other wording reaches a reader whose stream is
/// saturated, and whatever the throttle shed, the stream serves the read again once the rate
/// has refilled.
#[tokio::test]
async fn reads_answered_together_are_served_or_refused_with_a_modelled_throttle() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router(&engine);
    let stream_name = "rate-together";
    let (_, chunks) = seeded_stream(&router, &engine, stream_name, 2).await;
    let expected: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
    let addressing = json!({ "StreamName": stream_name });
    let earliest = json!({ "StartSelectorType": "EARLIEST" });

    // Eight reads of one stream submitted together: every one of them is in flight before
    // any is awaited to completion, so the endpoint answers them as arrivals of one stream.
    let together = tokio::join!(
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
        read_once(&router, &addressing, &earliest),
    );
    let answers = [
        together.0, together.1, together.2, together.3, together.4, together.5, together.6,
        together.7,
    ];

    let mut served = 0usize;
    for (index, response) in answers.iter().enumerate() {
        let case = format!("read {index} of the reads answered together");
        if status(response) == 200 {
            served += 1;
            split_payload(&case, response.body(), &expected);
            continue;
        }
        assert!(
            throttled_with_its_own_sentence(&case, response),
            "case {case:?}: expected the session or a modelled throttle, got {} ({}) {:?}",
            status(response),
            error_code(response),
            message(response)
        );
    }
    assert!(
        served >= PUBLISHED_CALLS_PER_SECOND,
        "case \"reads answered together\": expected at least the \
         {PUBLISHED_CALLS_PER_SECOND} calls a second the stream serves, got {served}"
    );

    let again = read_once_the_rate_refills(
        "the stream once the rate refilled",
        &router,
        &addressing,
        &earliest,
    )
    .await;
    split_payload("the stream once the rate refilled", again.body(), &expected);
}
