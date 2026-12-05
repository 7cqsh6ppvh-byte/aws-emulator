// SPDX-License-Identifier: CC0-1.0

//! The ORDER a `GetMedia` payload writes the chunks of a session in.
//!
//! The rule under test, one level above any single call:
//!
//! > The chunks a `GetMedia` session answers are written into the payload in increasing
//! > FRAGMENT-NUMBER order — "Kinesis Video Streams then returns a stream of chunks in
//! > order by fragment number" (`smithy_query(query="doc", shape="GetMedia")`) — whatever
//! > order this service's media log holds the run that session delivers in, and each
//! > chunk's framing carries its own chunk's metadata. A fragment number is minted when
//! > the service RECEIVES a fragment, while the log is held in the order the producer
//! > CAPTURED them, so the two orders disagree for every stream a reconnecting producer
//! > wrote — a new session states its own baseline and may name instants an earlier
//! > session already covered.
//!
//! The rows span what the rule generalises over: how many chunks the session carries (one,
//! two, three, four) crossed with EVERY arrangement of capture order against receive order
//! for that many fragments (each permutation of the capture instants over the receive
//! order), so the log the read serves is written in each order it can be. The selector is
//! varied too — the whole log, a cursor a stamp names, a cursor a fragment number names,
//! and a continuation token — because the order is the returned STREAM's and not one
//! selector's.
//!
//! A continuation token is checked against the same rule from the other side: resuming on
//! the token a chunk carried must deliver the chunks the session had left, in that same
//! order and with none of them skipped, which is what the token channel is for ("In the
//! event your GetMedia call terminates, you can use this continuation token in your next
//! request to get the next chunk where the last request terminated").
//!
//! Every answer is read over the wire through the router the production emulator mounts.
//! The media is produced through the ingest plane — its own state writer for the tables,
//! and `POST /putMedia` for the end-to-end case — which is the one write that takes a
//! fragment in capture order.

use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;

use media::ops::get_media::ID_TAGS;

use crate::control_plane_stream_reads::{error_code, status, Harness};
use crate::get_media::{
    in_fragment_number_order, read_ebml_element, read_kvs_tags, split_payload,
};
use crate::put_media_ingest::{cluster, ingest_headers, Container};

/// The epoch instant every capture and receive instant in this suite is laid out from, on
/// a whole second so an instant sent as epoch seconds is exact.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// Milliseconds between two consecutive capture instants.
const CAPTURE_SPACING_MILLIS: u64 = 10_000;

/// How far after the capture instants the receive instants of this suite sit, so the two
/// stamps cannot be confused for one another.
const RECEIVE_OFFSET_MILLIS: u64 = 1_000_000;

/// The address the ingest requests of this suite arrive on: this emulator's own data
/// endpoint host.
const HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The framing tags this suite reads (`GetMediaOutput$Payload`).
const FRAGMENT_NUMBER_TAG: &str = "AWS_KINESISVIDEO_FRAGMENT_NUMBER";
const CONTINUATION_TOKEN_TAG: &str = "AWS_KINESISVIDEO_CONTINUATION_TOKEN";

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// An epoch-millisecond instant as the epoch-seconds number restJson1 binds a timestamp
/// from. Every instant this suite sends is a whole second, which an `f64` carries exactly.
fn as_epoch_seconds(millis: u64) -> serde_json::Value {
    serde_json::json!(millis as f64 / 1000.0)
}

/// The media bytes of the fragment stored under `number`: distinct per fragment and of
/// differing lengths, so a chunk served under another's number cannot pass. ASCII, so the
/// bytes never spell the `Tags` element id the payload reader scans for.
fn chunk_bytes(number: usize) -> Vec<u8> {
    format!("chunk-{number}{}", "-media".repeat(number)).into_bytes()
}

/// `StartSelector` for a read of the whole log.
fn earliest() -> serde_json::Value {
    serde_json::json!({ "StartSelectorType": "EARLIEST" })
}

/// Every permutation of `0..count`, in lexicographic order: the arrangements of capture
/// order against receive order a log of that many fragments can be written in.
fn permutations(count: usize) -> Vec<Vec<usize>> {
    if count == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for first in 0..count {
        for mut rest in permutations(count - 1) {
            for place in &mut rest {
                if *place >= first {
                    *place += 1;
                }
            }
            let mut permutation = vec![first];
            permutation.extend(rest);
            all.push(permutation);
        }
    }
    all
}

/// Produce one fragment to `stream` through the ingest plane's own state writer — the one
/// write that takes a fragment in CAPTURE order — captured `capture_offset` and received
/// `receive_offset` milliseconds after [`BASE_MILLIS`], and check it was minted the number
/// its receive order owes it.
fn produce(
    harness: &Harness,
    case: &str,
    stream: &str,
    number: usize,
    capture_offset: u64,
    receive_offset: u64,
) {
    let state = media::state::service_state(&*harness.engine).expect("the media store");
    let mut store = state.lock();
    let minted = store
        .ingest_fragment(
            &*harness.engine,
            Some(stream),
            None,
            media::state::ProducedFragment {
                chunk: chunk_bytes(number),
                producer_timestamp: at(BASE_MILLIS + capture_offset),
                server_timestamp: at(BASE_MILLIS + receive_offset),
                duration_millis: 1_000,
            },
        )
        .unwrap_or_else(|| panic!("case {case:?}: a registered stream must take media"));
    assert_eq!(
        minted,
        number.to_string(),
        "case {case:?}: fragment numbers are minted in receive order, got {minted:?}"
    );
}

/// One chunk a payload carried: the media bytes before its own `Tags` element, and the
/// framing that element reports.
#[derive(Debug, Clone)]
struct DeliveredChunk {
    media: Vec<u8>,
    number: String,
    token: String,
}

/// Every chunk a payload carries, read without being told which chunks to expect: a chunk
/// is the media bytes up to its own `Tags` element, which ends it. Nothing is assumed
/// about WHICH chunks the payload delivered or in what order, so a payload that answered
/// the wrong ones is reported as the chunks it carried.
fn delivered(case: &str, payload: &[u8]) -> Vec<DeliveredChunk> {
    let mut chunks = Vec::new();
    let mut media_start = 0usize;
    let mut offset = 0usize;
    while offset < payload.len() {
        if !payload[offset..].starts_with(ID_TAGS) {
            offset += 1;
            continue;
        }
        let (_, _, used) = read_ebml_element(&payload[offset..]).unwrap_or_else(|| {
            panic!("case {case:?}: a Tags element at offset {offset} is not well formed")
        });
        let tags = read_kvs_tags(&payload[offset..]);
        let tag = |name: &str| {
            tags.iter()
                .find(|(held, _)| held == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        chunks.push(DeliveredChunk {
            media: payload[media_start..offset].to_vec(),
            number: tag(FRAGMENT_NUMBER_TAG),
            token: tag(CONTINUATION_TOKEN_TAG),
        });
        offset += used;
        media_start = offset;
    }
    assert_eq!(
        media_start,
        payload.len(),
        "case {case:?}: the payload carried {} byte(s) after the last chunk's framing",
        payload.len() - media_start
    );
    chunks
}

/// The fragment numbers a payload delivered, in the order it delivered them.
fn numbers_of(chunks: &[DeliveredChunk]) -> Vec<String> {
    chunks.iter().map(|chunk| chunk.number.clone()).collect()
}

/// The fragment numbers the media log holds for the stream `arn` names, in the LOG's own
/// (capture) order — the order a cursor names a position in, which is not the order a
/// payload answers them in.
fn log_order(harness: &Harness, arn: &str) -> Vec<String> {
    let state = media::state::service_state(&*harness.engine).expect("the media store");
    let store = state.lock();
    store
        .log_by_arn(arn)
        .map(|log| {
            log.fragments
                .iter()
                .map(|fragment| fragment.fragment_number.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// `numbers`, in the order a payload answers the chunks carrying them: by fragment number
/// ([`in_fragment_number_order`]).
fn answered_in_number_order(numbers: &[String]) -> Vec<String> {
    in_fragment_number_order(numbers)
        .into_iter()
        .map(|at| numbers[at].clone())
        .collect()
}

/// Assert the rule over one payload: the numbers it delivered increase, and every chunk
/// carries the media bytes the fragment it names was stored with.
fn assert_in_fragment_number_order(case: &str, chunks: &[DeliveredChunk]) {
    let numbers = numbers_of(chunks);
    let values: Vec<u128> = numbers
        .iter()
        .map(|number| {
            number.parse().unwrap_or_else(|_| {
                panic!("case {case:?}: a fragment number must be decimal, got {number:?}")
            })
        })
        .collect();
    assert!(
        values.windows(2).all(|pair| pair[0] < pair[1]),
        "case {case:?}: the chunks must be answered in order by fragment number, got \
         {numbers:?}"
    );
    for chunk in chunks {
        let number: usize = chunk.number.parse().unwrap_or_default();
        assert_eq!(
            chunk.media,
            chunk_bytes(number),
            "case {case:?}: the chunk framed as fragment {number} must carry that \
             fragment's own media, got {:?}",
            String::from_utf8_lossy(&chunk.media)
        );
    }
}

/// RULE: every `GetMedia` payload answers its chunks in increasing fragment-number order,
/// whatever order the log holds them in — over every arrangement of capture order against
/// receive order, and for each start selector that names where a session begins.
#[tokio::test]
async fn a_payload_answers_its_chunks_in_fragment_number_order() {
    let harness = Harness::new();
    let mut probe = 0usize;
    for held in 1..=4usize {
        for captures in permutations(held) {
            probe += 1;
            let case = format!("{held} fragment(s), captured in the order {captures:?}");
            let name = format!("number-order-probe-{probe}");
            harness.create_stream(&name).await;
            let addressing = serde_json::json!({ "StreamName": name });

            // The fragments, in RECEIVE order: fragment `number` is minted `number` and
            // captured where this permutation places it.
            for (index, capture) in captures.iter().enumerate() {
                produce(
                    &harness,
                    &case,
                    &name,
                    index + 1,
                    *capture as u64 * CAPTURE_SPACING_MILLIS,
                    RECEIVE_OFFSET_MILLIS + index as u64 * CAPTURE_SPACING_MILLIS,
                );
            }

            // The whole log: every chunk it holds, in fragment-number order.
            let whole = harness.get_media(&addressing, earliest()).await;
            assert_eq!(
                status(&whole),
                200,
                "case {case:?}: the EARLIEST read expected HTTP 200, got {} ({})",
                status(&whole),
                error_code(&whole)
            );
            let chunks = delivered(&case, whole.body());
            assert_in_fragment_number_order(&format!("{case} [EARLIEST]"), &chunks);
            let every_number: Vec<String> = (1..=held).map(|number| number.to_string()).collect();
            assert_eq!(
                numbers_of(&chunks),
                every_number,
                "case {case:?}: an EARLIEST read answers every chunk the log holds, in \
                 order by fragment number"
            );

            // The same rule for a session that starts inside the log, however it was
            // asked for: a capture instant, a receive instant, the chunk after a fragment
            // number, the latest chunk, and a continuation token.
            let mut selectors = vec![
                ("NOW".to_string(), serde_json::json!({ "StartSelectorType": "NOW" })),
                (
                    "PRODUCER_TIMESTAMP".to_string(),
                    serde_json::json!({
                        "StartSelectorType": "PRODUCER_TIMESTAMP",
                        "StartTimestamp": as_epoch_seconds(BASE_MILLIS + CAPTURE_SPACING_MILLIS),
                    }),
                ),
                (
                    "SERVER_TIMESTAMP".to_string(),
                    serde_json::json!({
                        "StartSelectorType": "SERVER_TIMESTAMP",
                        "StartTimestamp": as_epoch_seconds(
                            BASE_MILLIS + RECEIVE_OFFSET_MILLIS + CAPTURE_SPACING_MILLIS,
                        ),
                    }),
                ),
            ];
            for number in 1..=held {
                selectors.push((
                    format!("FRAGMENT_NUMBER after {number}"),
                    serde_json::json!({
                        "StartSelectorType": "FRAGMENT_NUMBER",
                        "AfterFragmentNumber": number.to_string(),
                    }),
                ));
            }
            for chunk in &chunks {
                selectors.push((
                    format!("CONTINUATION_TOKEN handed out with {}", chunk.number),
                    serde_json::json!({
                        "StartSelectorType": "CONTINUATION_TOKEN",
                        "ContinuationToken": chunk.token,
                    }),
                ));
            }

            for (selector_case, selector) in selectors {
                let read = harness.get_media(&addressing, selector).await;
                assert_eq!(
                    status(&read),
                    200,
                    "case {case:?} [{selector_case}]: expected HTTP 200, got {} ({})",
                    status(&read),
                    error_code(&read)
                );
                assert_in_fragment_number_order(
                    &format!("{case} [{selector_case}]"),
                    &delivered(&format!("{case} [{selector_case}]"), read.body()),
                );
            }
        }
    }
}

/// RULE (the token side of the same one): the token a chunk's framing carried resumes with
/// the chunks that session had left to deliver — in the same fragment-number order, and
/// with none of them skipped — so a client whose call terminated mid-stream still reads
/// every chunk the stream holds. The token the LAST chunk carried resumes where a session
/// that delivered everything stops, which is an empty payload until something is produced.
///
/// A cursor names ONE position in the log, so where the delivered order and the log's own
/// disagree the run that position names can also carry a chunk the session already handed
/// over: the rows below pin exactly which chunks each resumption answers, repeats
/// included, because a repeated chunk is media the client already has while a skipped one
/// is media no read would hand it at all.
#[tokio::test]
async fn resuming_on_a_chunks_token_delivers_the_chunks_it_had_left() {
    let harness = Harness::new();
    let mut probe = 0usize;
    for captures in permutations(4) {
        probe += 1;
        let case = format!("four fragments, captured in the order {captures:?}");
        let name = format!("number-order-resume-probe-{probe}");
        let arn = harness.create_stream(&name).await;
        let addressing = serde_json::json!({ "StreamName": name });
        for (index, capture) in captures.iter().enumerate() {
            produce(
                &harness,
                &case,
                &name,
                index + 1,
                *capture as u64 * CAPTURE_SPACING_MILLIS,
                RECEIVE_OFFSET_MILLIS + index as u64 * CAPTURE_SPACING_MILLIS,
            );
        }

        let whole = harness.get_media(&addressing, earliest()).await;
        assert_eq!(
            status(&whole),
            200,
            "case {case:?}: the EARLIEST read expected HTTP 200, got {} ({})",
            status(&whole),
            error_code(&whole)
        );
        let chunks = delivered(&case, whole.body());
        let answered = numbers_of(&chunks);
        // The log's OWN order, which is what a cursor names a position in.
        let in_the_log = log_order(&harness, &arn);

        for (delivered_so_far, chunk) in chunks.iter().enumerate() {
            let selector_case = format!("{case}: resuming after fragment {}", chunk.number);
            let resumed = harness
                .get_media(
                    &addressing,
                    serde_json::json!({
                        "StartSelectorType": "CONTINUATION_TOKEN",
                        "ContinuationToken": chunk.token,
                    }),
                )
                .await;
            assert_eq!(
                status(&resumed),
                200,
                "case {selector_case:?}: expected HTTP 200, got {} ({})",
                status(&resumed),
                error_code(&resumed)
            );
            let resumed_chunks = delivered(&selector_case, resumed.body());
            assert_in_fragment_number_order(&selector_case, &resumed_chunks);
            let resumed_numbers = numbers_of(&resumed_chunks);

            // Nothing the session had left is skipped: every chunk the first read had not
            // handed over by the time this token was read is delivered by the read that
            // resumes on it. And exactly WHICH chunks that read answers follows from the
            // cursor being one log position: the run of the log from the lowest position
            // any chunk still to deliver sits at, answered in fragment-number order.
            let left: Vec<String> = answered[delivered_so_far + 1..].to_vec();
            for number in &left {
                assert!(
                    resumed_numbers.contains(number),
                    "case {selector_case:?}: fragment {number} had not been delivered yet, \
                     so the resumed session must carry it, got {resumed_numbers:?}"
                );
            }
            let resumes_at = left
                .iter()
                .filter_map(|number| in_the_log.iter().position(|held| held == number))
                .min()
                .unwrap_or(in_the_log.len());
            let expected = answered_in_number_order(&in_the_log[resumes_at..]);
            assert_eq!(
                resumed_numbers, expected,
                "case {selector_case:?}: the token names the log position fragment(s) \
                 {left:?} begin at, so the resumed session answers {expected:?}, got \
                 {resumed_numbers:?}"
            );
            if left.is_empty() {
                assert!(
                    resumed.body().is_empty(),
                    "case {selector_case:?}: the session had delivered every chunk, so its \
                     last token resumes with an empty payload, got {resumed_numbers:?}"
                );
            }
        }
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

/// RULE, through the real ingest plane: a producer session naming capture instants an
/// earlier session already covered has its fragment taken into the log between the ones
/// already held, and a read of that stream still answers the chunks in order by fragment
/// number.
#[tokio::test]
async fn a_reconnecting_producers_media_is_read_back_in_fragment_number_order() {
    let case = "two sessions, the second captured inside the span the first covered";
    let harness = Harness::new();
    let name = "number-order-reconnecting-producer";
    let arn = harness.create_stream(name).await;

    // The first session: two Clusters ten seconds apart, stamped with the epoch instants
    // they name. The second: one Cluster captured between them.
    for (session, timecodes, marker) in [
        ("the first session", vec![BASE_MILLIS, BASE_MILLIS + 10_000], 0xA1u8),
        ("the second session", vec![BASE_MILLIS + 5_000], 0xB2),
    ] {
        let response = put_media(
            &harness,
            &ingest_headers(
                ("x-amzn-stream-name", name.to_string()),
                "ABSOLUTE",
                at(BASE_MILLIS),
            ),
            Container::of(
                timecodes
                    .iter()
                    .map(|timecode| cluster(*timecode, 2, 33, marker))
                    .collect(),
            )
            .bytes(),
        )
        .await;
        assert_eq!(
            status(&response),
            200,
            "case {case:?} [{session}]: expected HTTP 200, got {} ({}) {:?}",
            status(&response),
            error_code(&response),
            String::from_utf8_lossy(response.body())
        );
    }

    let read = harness
        .get_media(&serde_json::json!({ "StreamName": name }), earliest())
        .await;
    assert_eq!(
        status(&read),
        200,
        "case {case:?}: the EARLIEST read expected HTTP 200, got {} ({})",
        status(&read),
        error_code(&read)
    );

    // What the log holds, with each fragment's own media bytes, in the order the payload
    // must carry them: by fragment number. The log itself is in capture order, so the
    // fragment the second session produced (number 3) sits between the first session's.
    let mut held: Vec<(String, Vec<u8>)> = {
        let state = media::state::service_state(&*harness.engine).expect("the media store");
        let store = state.lock();
        store
            .log_by_arn(&arn)
            .map(|log| {
                log.fragments
                    .iter()
                    .map(|fragment| (fragment.fragment_number.clone(), fragment.chunk.clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(
        held.len(),
        3,
        "case {case:?}: expected the three persisted fragments on the log, got {}",
        held.len()
    );
    held.sort_by_key(|(number, _)| number.parse::<u128>().unwrap_or(u128::MAX));
    let expected_media: Vec<&[u8]> = held.iter().map(|(_, chunk)| chunk.as_slice()).collect();
    let answered: Vec<String> = split_payload(case, read.body(), &expected_media)
        .iter()
        .map(|chunk| chunk.tag(FRAGMENT_NUMBER_TAG))
        .collect();
    assert_eq!(
        answered,
        vec!["1".to_string(), "2".to_string(), "3".to_string()],
        "case {case:?}: the three persisted fragments must be answered in order by \
         fragment number, got {answered:?}"
    );
}
