// SPDX-License-Identifier: CC0-1.0

//! What a stream holds when an ingest arrives at a per-stream ceiling of this store's
//! media log, and the capture instant of the fragment it brings puts that fragment
//! anywhere in the log but its end.
//!
//! The rule under test: the eviction a bounded log runs is what makes ROOM for the write
//! that triggered it, so the fragment that write just stored is never what the eviction
//! removes — what goes is the oldest fragment the log was already holding. A producer is
//! acknowledged `PERSISTED` for a fragment, so every read plane of the stream reports it:
//! `GetMedia` serves it and the archive (`ListFragments`) lists it. The media log is
//! ordered by the instant the producer CAPTURED each fragment at, not by the order the
//! fragments were received, so the fragment just stored is not always the last element of
//! it: a reconnecting producer's session legitimately names instants an earlier session
//! already covered, and its fragment can land anywhere in that order, the oldest end
//! included.
//!
//! The rows differ along what the rule generalises over: which ceiling binds (the count
//! of fragments, or the media bytes they carry) and where the capture instant of the
//! newly stored fragment puts it in the log (before everything held, between two held
//! fragments, after everything held).
//!
//! The cursor half of the same write is pinned too: a continuation token a reader was
//! already handed for a fragment the log STILL holds keeps naming that fragment across
//! the eviction, whatever position the new fragment took.
//!
//! Every assertion goes over the wire through the router the production emulator mounts,
//! reusing the container builders in [`crate::put_media_ingest`] and the payload reader in
//! [`crate::get_media`].

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as control_plane;
use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;
use smithy_server_runtime::MultiServiceRouter;

use crate::get_media::{in_fragment_number_order, split_payload};
use crate::put_media_ingest::{cluster, cluster_of_frame_bytes, ingest_headers, Container};

/// The signing region every request in this suite uses.
const REGION: &str = "us-east-1";

/// The address every request in this suite arrives on.
const HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The epoch instant the sessions of this suite are laid out from: a whole second well in
/// the past, as a producer's own capture instants are.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// The milliseconds between two consecutive capture instants of the session that fills a
/// log.
const SPACING_MILLIS: u64 = 10;

/// How far outside the run of instants a filled log holds the reconnecting session's
/// fragment is captured, for the rows that put it outside that run.
const OUTSIDE_MILLIS: u64 = 10_000;

/// One router over one engine carrying the three services this round trip needs: the
/// control plane that creates the stream, this ingest/media service, and the archive read
/// plane that lists the ingested fragments.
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
        router.register_service(archived_media::EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// The SigV4 credential scope every request carries: its service field is the routing
    /// key the Kinesis Video services share.
    fn authorization() -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261127/{REGION}/kinesisvideo/\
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

    /// Create every stream of `names` through the control plane and answer the `StreamARN`
    /// it minted for each, once all of them are reported `ACTIVE` — the state a client
    /// waits for before reading a stream it just created, and the one the archive read
    /// plane serves.
    ///
    /// The creates are all issued first and the statuses polled afterwards, so the
    /// transitions the control plane owes run alongside one another instead of one after
    /// the next.
    async fn create_streams(&self, names: &[String]) -> Vec<String> {
        let mut arns = Vec::new();
        for name in names {
            let response = self
                .call(
                    "/createStream",
                    &serde_json::json!({ "StreamName": name, "DataRetentionInHours": 1 }),
                )
                .await;
            assert_eq!(
                status(&response),
                200,
                "case \"create {name}\": expected HTTP 200, got {} {}",
                status(&response),
                text(&response)
            );
            arns.push(
                json(&response)
                    .get("StreamARN")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| panic!("case \"create {name}\": no StreamARN in the answer"))
                    .to_string(),
            );
        }
        // Waits for the CONDITION, not for a span: it looks again until the status holds,
        // under a deadline far longer than the transition needs.
        for name in names {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            let mut last = String::new();
            while std::time::Instant::now() < deadline {
                let described = self
                    .call("/describeStream", &serde_json::json!({ "StreamName": name }))
                    .await;
                last = json(&described)["StreamInfo"]["Status"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if last == "ACTIVE" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                last, "ACTIVE",
                "case \"create {name}\": expected Status ACTIVE before the deadline, got {last:?}"
            );
        }
        arns
    }

    /// The media log this service holds for the stream `arn` names, in log order, as
    /// `(fragment number, chunk)` pairs.
    fn held(&self, arn: &str) -> Vec<(String, Vec<u8>)> {
        let state = media::state::service_state(&*self.engine).expect("the media store");
        let store = state.lock();
        store
            .log_by_arn(arn)
            .map(|log| {
                log.fragments
                    .iter()
                    .map(|fragment| (fragment.fragment_number.clone(), fragment.chunk.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `GetMedia` on the stream `name` names, with `selector` as its `StartSelector`.
    async fn get_media(
        &self,
        name: &str,
        selector: serde_json::Value,
    ) -> http::Response<Bytes> {
        self.call(
            "/getMedia",
            &serde_json::json!({ "StreamName": name, "StartSelector": selector }),
        )
        .await
    }

    /// The fragment numbers the ARCHIVE read plane lists for the stream `name` names,
    /// over the producer-timestamp window `[start_millis, end_millis]`.
    ///
    /// A window rather than the whole archive, so one page carries every fragment it
    /// selects.
    async fn archived(&self, name: &str, start_millis: u64, end_millis: u64) -> Vec<String> {
        let response = self
            .call(
                "/listFragments",
                &serde_json::json!({
                    "StreamName": name,
                    "FragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": {
                            "StartTimestamp": start_millis as f64 / 1000.0,
                            "EndTimestamp": end_millis as f64 / 1000.0,
                        },
                    },
                }),
            )
            .await;
        assert_eq!(
            status(&response),
            200,
            "case \"listFragments {name}\": expected HTTP 200, got {} {}",
            status(&response),
            text(&response)
        );
        json(&response)
            .get("Fragments")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|fragment| {
                fragment
                    .get("FragmentNumber")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }
}

fn status(response: &http::Response<Bytes>) -> u16 {
    response.status().as_u16()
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

/// The fragment numbers the `PERSISTED` acknowledgements of one ingest answer carry, in
/// order: the body is a stream of acknowledgements, one JSON object per line.
fn persisted_numbers(case: &str, response: &http::Response<Bytes>) -> Vec<String> {
    text(response)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|error| {
                panic!("case {case:?}: an acknowledgement is not JSON ({error}): {line:?}")
            })
        })
        .filter(|acknowledgement| {
            acknowledgement.get("EventType").and_then(serde_json::Value::as_str) == Some("PERSISTED")
        })
        .map(|acknowledgement| {
            acknowledgement
                .get("FragmentNumber")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// What a `GetMedia` payload delivered, as `(fragment number, continuation token)` per
/// chunk, read out of the `AWS_KINESISVIDEO_*` tags the response frames each chunk with
/// against `chunks` — the media the log holds for the run the read was expected to serve.
fn delivered(case: &str, payload: &[u8], chunks: &[Vec<u8>]) -> Vec<(String, String)> {
    let borrowed: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
    split_payload(case, payload, &borrowed)
        .iter()
        .map(|chunk| {
            (
                chunk.tag("AWS_KINESISVIDEO_FRAGMENT_NUMBER"),
                chunk.tag("AWS_KINESISVIDEO_CONTINUATION_TOKEN"),
            )
        })
        .collect()
}

/// The headers of one ABSOLUTE ingest session, whose Cluster timecodes name epoch
/// milliseconds: what a reconnecting producer sends, each connection a session of its own.
fn absolute_session(name: &str) -> Vec<(&'static str, String)> {
    ingest_headers(
        ("x-amzn-stream-name", name.to_string()),
        "ABSOLUTE",
        SystemTime::UNIX_EPOCH + Duration::from_millis(BASE_MILLIS),
    )
}

/// One row: where the capture instant of the fragment the reconnecting session brings puts
/// it in a log that is already at a ceiling.
struct Row {
    case: &'static str,
    /// The ABSOLUTE timecode that session's one Cluster carries.
    timecode: u64,
}

/// RULE: the eviction a log at its ceiling runs makes room for the write that triggered
/// it, so the fragment just stored is never what goes — whatever its capture instant makes
/// its position in the log — and every read plane of the stream reports the fragment the
/// producer was acknowledged for.
#[tokio::test]
async fn the_fragment_an_ingest_just_stored_survives_the_count_ceiling() {
    let ceiling = media::state::MAX_STORED_FRAGMENTS_PER_STREAM;
    // The run of instants the filling session covers: the log's oldest fragment is
    // captured at `BASE_MILLIS`, its newest `(ceiling - 1) * SPACING_MILLIS` later.
    let newest_filled = BASE_MILLIS + (ceiling as u64 - 1) * SPACING_MILLIS;
    let rows = [
        Row {
            case: "captured before every fragment the log holds",
            timecode: BASE_MILLIS - OUTSIDE_MILLIS,
        },
        Row {
            case: "captured between two fragments the log holds",
            timecode: BASE_MILLIS + (ceiling as u64 / 2) * SPACING_MILLIS + SPACING_MILLIS / 2,
        },
        Row {
            case: "captured after every fragment the log holds",
            timecode: newest_filled + OUTSIDE_MILLIS,
        },
    ];

    let harness = Harness::new();
    let names: Vec<String> = (0..rows.len())
        .map(|row| format!("ceiling-probe-{row}"))
        .collect();
    let arns = harness.create_streams(&names).await;

    for (row, (name, arn)) in rows.iter().zip(names.iter().zip(arns.iter())) {
        let case = row.case;
        // One session fills the log exactly to its count ceiling: one tiny frame per
        // Cluster, so the count is what binds and the test stays small.
        let filling = Container::of(
            (0..ceiling)
                .map(|at| {
                    cluster(
                        BASE_MILLIS + at as u64 * SPACING_MILLIS,
                        1,
                        0,
                        (at % 251) as u8,
                    )
                })
                .collect(),
        );
        let filled = harness
            .put_media(&absolute_session(name), filling.bytes())
            .await;
        assert_eq!(
            status(&filled),
            200,
            "case {case:?}: filling the log expected HTTP 200, got {} {}",
            status(&filled),
            text(&filled)
        );
        let before = harness.held(arn);
        assert_eq!(
            before.len(),
            ceiling,
            "case {case:?}: expected the log at its ceiling of {ceiling}, got {}",
            before.len()
        );

        // A cursor a reader is handed BEFORE the eviction, naming a fragment the log goes
        // on holding: it must still name that fragment afterwards.
        let read = harness
            .get_media(name, serde_json::json!({ "StartSelectorType": "EARLIEST" }))
            .await;
        assert_eq!(
            status(&read),
            200,
            "case {case:?}: reading the full log expected HTTP 200, got {} ({}) {}",
            status(&read),
            error_code(&read),
            text(&read)
        );
        let chunks_before: Vec<Vec<u8>> = before.iter().map(|(_, chunk)| chunk.clone()).collect();
        let served_before = delivered(case, read.body(), &chunks_before);
        let cursor_at = 5usize;
        let token = served_before[cursor_at].1.clone();
        let resumes_at = served_before[cursor_at + 1].0.clone();

        // The reconnecting session: one Cluster, whose instant this row places.
        let reconnect = Container::of(vec![cluster(row.timecode, 1, 0, 0x7E)]);
        let ingested = harness
            .put_media(&absolute_session(name), reconnect.bytes())
            .await;
        assert_eq!(
            status(&ingested),
            200,
            "case {case:?}: the reconnecting session expected HTTP 200, got {} {}",
            status(&ingested),
            text(&ingested)
        );
        let acknowledged = persisted_numbers(case, &ingested);
        assert_eq!(
            acknowledged.len(),
            1,
            "case {case:?}: expected one PERSISTED acknowledgement, got {acknowledged:?}"
        );
        let stored = acknowledged[0].clone();

        // The log stays inside its ceiling, and what it dropped is the fragment it had
        // held longest — never the one just stored.
        let after = harness.held(arn);
        let numbers: Vec<String> = after.iter().map(|(number, _)| number.clone()).collect();
        assert_eq!(
            after.len(),
            ceiling,
            "case {case:?}: the log must stay at its ceiling of {ceiling}, got {}",
            after.len()
        );
        assert!(
            numbers.contains(&stored),
            "case {case:?}: the log must hold the fragment acknowledged PERSISTED \
             ({stored}), got {} fragment(s) from {:?} to {:?}",
            numbers.len(),
            numbers.first(),
            numbers.last()
        );
        let went: Vec<String> = before
            .iter()
            .map(|(number, _)| number.clone())
            .filter(|number| !numbers.contains(number))
            .collect();
        assert_eq!(
            went,
            vec![before[0].0.clone()],
            "case {case:?}: expected the fragment held longest ({}) to be the one dropped, \
             got {went:?}",
            before[0].0
        );

        // GetMedia serves it: the fragment a producer was acknowledged for is media of
        // the stream.
        let served = harness
            .get_media(name, serde_json::json!({ "StartSelectorType": "EARLIEST" }))
            .await;
        assert_eq!(
            status(&served),
            200,
            "case {case:?}: reading after the eviction expected HTTP 200, got {} ({}) {}",
            status(&served),
            error_code(&served),
            text(&served)
        );
        let chunks_after: Vec<Vec<u8>> = after.iter().map(|(_, chunk)| chunk.clone()).collect();
        // The media of that log in the order a payload answers it: by fragment number,
        // which the log's own (capture) order is not once a reconnecting session has
        // written into it.
        let answered_after: Vec<Vec<u8>> = in_fragment_number_order(&numbers)
            .iter()
            .map(|at| chunks_after[*at].clone())
            .collect();
        let served_numbers: Vec<String> = delivered(case, served.body(), &answered_after)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert!(
            served_numbers.contains(&stored),
            "case {case:?}: GetMedia must serve the fragment acknowledged PERSISTED \
             ({stored}), got {} chunk(s) ending {:?}",
            served_numbers.len(),
            served_numbers.last()
        );

        // And so does the stream's other read plane, for the same fragment.
        let listed = harness
            .archived(name, row.timecode - 1_000, row.timecode + 1_000)
            .await;
        assert!(
            listed.contains(&stored),
            "case {case:?}: the archive must list the fragment acknowledged PERSISTED \
             ({stored}), got {listed:?}"
        );

        // The cursor handed out before the eviction still names its own fragment, which
        // the log still holds.
        let resumed = harness
            .get_media(
                name,
                serde_json::json!({
                    "StartSelectorType": "CONTINUATION_TOKEN",
                    "ContinuationToken": token,
                }),
            )
            .await;
        assert_eq!(
            status(&resumed),
            200,
            "case {case:?}: resuming after the eviction expected HTTP 200, got {} ({}) {}",
            status(&resumed),
            error_code(&resumed),
            text(&resumed)
        );
        let at = numbers
            .iter()
            .position(|number| *number == resumes_at)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the log must still hold fragment {resumes_at}, got {} \
                     fragment(s) from {:?} to {:?}",
                    numbers.len(),
                    numbers.first(),
                    numbers.last()
                )
            });
        // The run that cursor names, answered in fragment-number order: the fragment the
        // cursor resumes at is the lowest-numbered of that run, since what the
        // reconnecting session added carries the stream's newest number.
        let run_numbers: Vec<String> = numbers[at..].to_vec();
        let answered_run: Vec<Vec<u8>> = in_fragment_number_order(&run_numbers)
            .iter()
            .map(|offset| chunks_after[at + *offset].clone())
            .collect();
        let first_resumed = delivered(case, resumed.body(), &answered_run)
            .first()
            .map(|(number, _)| number.clone())
            .unwrap_or_default();
        assert_eq!(
            first_resumed, resumes_at,
            "case {case:?}: the cursor must still resume at fragment {resumes_at}, got \
             {first_resumed:?}"
        );
    }
}

/// RULE: the same at the BYTES ceiling — the eviction makes room for the write that
/// triggered it, so the fragment just stored stays whatever its capture instant is, and
/// the floor of one fragment is that fragment and not the one the log happened to hold.
#[tokio::test]
async fn the_fragment_an_ingest_just_stored_survives_the_byte_ceiling() {
    // Two fragments of this size are past the bytes ceiling while each is inside the
    // ceiling on one request, so the second ingest is what the eviction runs for.
    let frame_bytes = media::state::MAX_STORED_MEDIA_BYTES_PER_STREAM / 2 + 1_000_000;
    let held_at = BASE_MILLIS + OUTSIDE_MILLIS;
    let rows = [
        Row {
            case: "captured before the fragment the log holds",
            timecode: BASE_MILLIS,
        },
        Row {
            case: "captured after the fragment the log holds",
            timecode: held_at + OUTSIDE_MILLIS,
        },
    ];

    let harness = Harness::new();
    let names: Vec<String> = (0..rows.len())
        .map(|row| format!("bytes-probe-{row}"))
        .collect();
    let arns = harness.create_streams(&names).await;

    for (row, (name, arn)) in rows.iter().zip(names.iter().zip(arns.iter())) {
        let case = row.case;
        // One session puts half the ceiling plus a megabyte on the log.
        let filling = Container::of(vec![cluster_of_frame_bytes(held_at, frame_bytes, 0x11)]);
        let filled = harness
            .put_media(&absolute_session(name), filling.bytes())
            .await;
        assert_eq!(
            status(&filled),
            200,
            "case {case:?}: filling the log expected HTTP 200, got {} {}",
            status(&filled),
            text(&filled)
        );
        assert_eq!(
            harness.held(arn).len(),
            1,
            "case {case:?}: expected the log holding the one fragment just ingested"
        );

        // The reconnecting session, whose fragment takes the log past the bytes ceiling.
        let reconnect = Container::of(vec![cluster_of_frame_bytes(
            row.timecode,
            frame_bytes,
            0x22,
        )]);
        let ingested = harness
            .put_media(&absolute_session(name), reconnect.bytes())
            .await;
        assert_eq!(
            status(&ingested),
            200,
            "case {case:?}: the reconnecting session expected HTTP 200, got {} {}",
            status(&ingested),
            text(&ingested)
        );
        let acknowledged = persisted_numbers(case, &ingested);
        assert_eq!(
            acknowledged.len(),
            1,
            "case {case:?}: expected one PERSISTED acknowledgement, got {acknowledged:?}"
        );
        let stored = acknowledged[0].clone();

        // What the log kept is the fragment just stored, and the bytes it holds are back
        // inside the ceiling (or are that one fragment's own, which is the floor).
        let after = harness.held(arn);
        let numbers: Vec<String> = after.iter().map(|(number, _)| number.clone()).collect();
        assert_eq!(
            numbers,
            vec![stored.clone()],
            "case {case:?}: expected the log holding exactly the fragment acknowledged \
             PERSISTED ({stored}), got {numbers:?}"
        );

        // GetMedia serves that fragment's bytes, and the archive lists it.
        let served = harness
            .get_media(name, serde_json::json!({ "StartSelectorType": "EARLIEST" }))
            .await;
        assert_eq!(
            status(&served),
            200,
            "case {case:?}: reading after the eviction expected HTTP 200, got {} ({}) {}",
            status(&served),
            error_code(&served),
            text(&served)
        );
        let chunks_after: Vec<Vec<u8>> = after.iter().map(|(_, chunk)| chunk.clone()).collect();
        let served_numbers: Vec<String> = delivered(case, served.body(), &chunks_after)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert_eq!(
            served_numbers,
            vec![stored.clone()],
            "case {case:?}: GetMedia must serve the fragment acknowledged PERSISTED \
             ({stored}), got {served_numbers:?}"
        );
        let listed = harness
            .archived(name, row.timecode - 1_000, row.timecode + 1_000)
            .await;
        assert!(
            listed.contains(&stored),
            "case {case:?}: the archive must list the fragment acknowledged PERSISTED \
             ({stored}), got {listed:?}"
        );
    }
}
