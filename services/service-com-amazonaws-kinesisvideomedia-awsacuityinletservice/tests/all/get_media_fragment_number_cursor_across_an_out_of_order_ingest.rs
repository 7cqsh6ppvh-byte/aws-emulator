// SPDX-License-Identifier: CC0-1.0

//! A `GetMedia` FRAGMENT_NUMBER read of a log a reconnecting producer wrote.
//!
//! The rule under test, one level above any single call:
//!
//! > `StartSelectorType` FRAGMENT_NUMBER makes `AfterFragmentNumber` a resumption cursor
//! > over the stream's NUMBERING — "FRAGMENT_NUMBER - Start with the chunk after a specific
//! > fragment" — so the chunks a read has to deliver are every held fragment the stream
//! > numbered AFTER the one the caller named, whatever position the log holds them at. A
//! > number is minted in the order fragments are RECEIVED while the log is held in the order
//! > the producer CAPTURED them, so a fragment numbered later can sit at a lower index than
//! > the one named: a session is a contiguous run of the log to its end, so the cursor is the
//! > LOWEST index of the fragments the read has to deliver, and none of them is left
//! > undelivered by every FRAGMENT_NUMBER read.
//!
//! The rows span what the rule generalises over: WHERE the reconnecting session's capture
//! instant puts its fragments in the log (before every fragment held, on the instant one of
//! them already covers, between two of them, at the end — the plain append an in-order
//! producer makes, which is the case where index order and number order coincide), how many
//! fragments that session produces (none, one, two at either end), and how much media the log
//! holds (one chunk, three, five). Every number the log holds is read as `AfterFragmentNumber`,
//! not just the newest, so the rows cover the cursor at every position in the numbering.
//!
//! Every answer is read over the wire through the router the production emulator mounts; the
//! fragments are produced through the ingest plane's own state writer (`ingest_fragment`),
//! the one write that takes a fragment in capture order.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;

use media::ops::get_media::ID_TAGS;

use crate::control_plane_stream_reads::{error_code, status, Harness};
use crate::get_media::{in_fragment_number_order, read_kvs_tags, split_payload};

/// The epoch instant every capture instant in this suite is laid out from.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// The framing tag this suite reads out of each delivered chunk (`GetMediaOutput$Payload`).
const FRAGMENT_NUMBER_TAG: &str = "AWS_KINESISVIDEO_FRAGMENT_NUMBER";

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// The media bytes of the fragment stored under `number`: distinct per fragment, so a payload
/// that served the wrong chunk cannot pass.
fn chunk_bytes(number: usize) -> Vec<u8> {
    format!("fragment-{number:05}-media").into_bytes()
}

/// The slices [`split_payload`] takes, over media this suite built as owned buffers.
fn as_slices(media: &[Vec<u8>]) -> Vec<&[u8]> {
    media.iter().map(Vec::as_slice).collect()
}

/// `StartSelector` for a read of the whole log.
fn earliest() -> serde_json::Value {
    serde_json::json!({ "StartSelectorType": "EARLIEST" })
}

/// `StartSelector` for a read that starts with the chunk after fragment `number`.
fn after_fragment(number: &str) -> serde_json::Value {
    serde_json::json!({
        "StartSelectorType": "FRAGMENT_NUMBER",
        "AfterFragmentNumber": number,
    })
}

/// `numbers`, in the order a `GetMedia` payload answers the chunks carrying them: by fragment
/// number ([`in_fragment_number_order`]).
fn answered_in_number_order(numbers: &[String]) -> Vec<String> {
    in_fragment_number_order(numbers)
        .into_iter()
        .map(|at| numbers[at].clone())
        .collect()
}

/// One fragment number as a value, for the oracle's own comparison of the numbering.
fn value_of(number: &str) -> u128 {
    number.parse().unwrap_or(u128::MAX)
}

/// Produce one fragment captured `offset` milliseconds after [`BASE_MILLIS`] to `stream`,
/// through the ingest plane's one write, and answer the fragment number it minted.
///
/// The SERVER timestamp follows the order the fragments were received in, whatever their
/// capture instants do: it is when this service accepted the fragment, which a reconnecting
/// session cannot move backwards.
fn produce(harness: &Harness, case: &str, stream: &str, number: usize, offset: u64) -> String {
    let state = media::state::service_state(&*harness.engine).expect("the media store");
    let mut store = state.lock();
    let minted = store
        .ingest_fragment(
            &*harness.engine,
            Some(stream),
            None,
            media::state::ProducedFragment {
                chunk: chunk_bytes(number),
                producer_timestamp: at(BASE_MILLIS + offset),
                server_timestamp: at(BASE_MILLIS + 1_000_000 + number as u64),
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

/// The fragment numbers a payload delivered, read out of each delivered chunk's own framing
/// element by scanning for it: nothing is assumed about WHICH chunks the payload carries, so a
/// payload that delivered the wrong ones is reported as the numbers it carried.
fn delivered_fragment_numbers(payload: &[u8]) -> Vec<String> {
    let mut delivered = Vec::new();
    for offset in 0..payload.len() {
        if !payload[offset..].starts_with(ID_TAGS) {
            continue;
        }
        if let Some((_, number)) = read_kvs_tags(&payload[offset..])
            .into_iter()
            .find(|(tag, _)| tag == FRAGMENT_NUMBER_TAG)
        {
            delivered.push(number);
        }
    }
    delivered
}

/// One row: the capture instants (as milliseconds after [`BASE_MILLIS`]) the producer's first
/// session writes, and the ones a RECONNECTING session writes after them.
#[derive(Clone, Debug)]
struct Row {
    case: &'static str,
    first_session: &'static [u64],
    reconnected_session: &'static [u64],
}

/// The rows: the arriving capture instant lands at every place in the log order it can, over
/// logs of different lengths.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one in-order session, where index order IS number order",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[],
        },
        Row {
            case: "one chunk held, the reconnecting session captured earlier",
            first_session: &[10_000],
            reconnected_session: &[0],
        },
        Row {
            case: "one chunk held, the reconnecting session captured later",
            first_session: &[10_000],
            reconnected_session: &[20_000],
        },
        Row {
            case: "the arriving capture lands between two chunks held",
            first_session: &[10_000, 30_000],
            reconnected_session: &[20_000],
        },
        Row {
            case: "the arriving capture is older than every chunk held",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[0],
        },
        Row {
            case: "the arriving capture names the instant a held chunk already covers",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[20_000],
        },
        Row {
            case: "the arriving capture lands at the end of the log",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[40_000],
        },
        Row {
            case: "a reconnecting session at either end of the log",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[5_000, 40_000],
        },
        Row {
            case: "five chunks held, two arriving captures inside and before them",
            first_session: &[10_000, 20_000, 30_000, 40_000, 50_000],
            reconnected_session: &[15_000, 0],
        },
    ]
}

/// The fragment numbers the log holds, in the order it holds them: by capture instant, with
/// the fragments of one instant in the order they were received (a stable sort of the receive
/// order, which is what the ingest plane's capture-order insert leaves).
fn log_order(captured: &[(usize, u64)]) -> Vec<String> {
    let mut held = captured.to_vec();
    held.sort_by_key(|(_, offset)| *offset);
    held.iter().map(|(number, _)| number.to_string()).collect()
}

/// RULE: a FRAGMENT_NUMBER read starts with the chunk after the fragment the caller named over
/// the stream's NUMBERING, so it delivers every held fragment numbered after that one —
/// including one a reconnecting producer's session had taken into the log at a lower index than
/// the named fragment — and never a chunk numbered after the newest the log holds.
#[tokio::test]
async fn a_fragment_number_read_delivers_every_later_numbered_chunk() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let harness = Harness::new();
        let name = format!("number-cursor-probe-{index}");
        harness.create_stream(&name).await;
        let addressing = serde_json::json!({ "StreamName": name });

        // Each entry is (fragment number, capture offset): the first session's media written
        // in capture order, then a reconnecting session's, whose capture instants may name
        // instants the first session already covered.
        let mut captured: Vec<(usize, u64)> = Vec::new();
        for offset in row.first_session.iter().chain(row.reconnected_session) {
            let number = captured.len() + 1;
            produce(&harness, case, &name, number, *offset);
            captured.push((number, *offset));
        }
        let in_the_log = log_order(&captured);

        // Every number the log holds, read as the fragment the session starts after.
        for after in &in_the_log {
            // The oracle: the chunks this read has to deliver are the ones numbered after
            // `after`; the session is a contiguous run of the log to its end from the lowest
            // index of those, answered in fragment-number order.
            let cursor = in_the_log
                .iter()
                .position(|number| value_of(number) > value_of(after))
                .unwrap_or(in_the_log.len());
            let expected = answered_in_number_order(&in_the_log[cursor..]);

            let response = harness.get_media(&addressing, after_fragment(after)).await;
            assert_eq!(
                status(&response),
                200,
                "case {case:?}: reading after fragment {after} expected HTTP 200, got {} ({})",
                status(&response),
                error_code(&response)
            );
            let answered = delivered_fragment_numbers(response.body());
            assert_eq!(
                answered, expected,
                "case {case:?}: the read after fragment {after} must deliver {expected:?} \
                 from the log {in_the_log:?}, got {answered:?}"
            );
            // The invariant the ordering above exists for: no fragment the stream numbered
            // after the named one is left out, wherever the log holds it.
            for number in &in_the_log {
                if value_of(number) > value_of(after) {
                    assert!(
                        answered.contains(number),
                        "case {case:?}: the read after fragment {after} skipped fragment \
                         {number}, which this stream numbered later; it answered {answered:?}"
                    );
                }
            }
            // And no chunk is answered under a number the log does not hold, nor any chunk
            // numbered after the newest one held.
            let newest = in_the_log.iter().map(|number| value_of(number)).max();
            for number in &answered {
                assert!(
                    in_the_log.contains(number),
                    "case {case:?}: the read after fragment {after} answered fragment \
                     {number}, which the log {in_the_log:?} does not hold"
                );
                assert!(
                    newest.is_some_and(|newest| value_of(number) <= newest),
                    "case {case:?}: the read after fragment {after} answered fragment \
                     {number}, past the newest number the log holds"
                );
            }
            // The media bytes delivered are those fragments' own, in that order: the framing
            // alone would not catch a chunk served under another's number.
            let delivered_media: Vec<Vec<u8>> = expected
                .iter()
                .map(|number| chunk_bytes(number.parse().expect("a decimal fragment number")))
                .collect();
            split_payload(
                &format!("{case}: read after fragment {after}"),
                response.body(),
                &as_slices(&delivered_media),
            );
        }
    }
}

/// RULE (the same one, as the client that resumes sees it): a reader that read the log and
/// resumes with the highest fragment number it was handed is given the fragments the stream
/// numbered after that one, so a fragment a reconnecting producer's session had taken into the
/// log at an earlier capture instant still reaches it.
#[tokio::test]
async fn resuming_on_the_highest_number_seen_hands_over_what_was_minted_after_it() {
    let case = "resume on the highest number a whole-log read handed out";
    let harness = Harness::new();
    let name = "number-cursor-resume-probe";
    harness.create_stream(name).await;
    let addressing = serde_json::json!({ "StreamName": name });

    // Two in-order captures, read whole: the client's highest number seen is the newest.
    let mut captured: Vec<(usize, u64)> = Vec::new();
    for offset in [10_000u64, 30_000] {
        let number = captured.len() + 1;
        produce(&harness, case, name, number, offset);
        captured.push((number, offset));
    }
    let first = harness.get_media(&addressing, earliest()).await;
    assert_eq!(
        status(&first),
        200,
        "case {case:?}: the first read expected HTTP 200, got {} ({})",
        status(&first),
        error_code(&first)
    );
    let seen = delivered_fragment_numbers(first.body());
    assert_eq!(
        seen,
        vec!["1".to_string(), "2".to_string()],
        "case {case:?}: the first read must hand over both chunks, got {seen:?}"
    );
    let highest_seen = seen
        .iter()
        .max_by_key(|number| value_of(number))
        .cloned()
        .unwrap_or_default();

    // A reconnecting session captures INSIDE the span the log already covers: the number it
    // mints is the newest, while the log takes it at the middle index.
    let number = captured.len() + 1;
    produce(&harness, case, name, number, 20_000);
    captured.push((number, 20_000));
    let in_the_log = log_order(&captured);
    assert_eq!(
        in_the_log,
        vec!["1".to_string(), "3".to_string(), "2".to_string()],
        "case {case:?}: the arriving capture must land between the two held, got {in_the_log:?}"
    );

    // The reader resumes after the highest number it has seen: the fragment minted after it
    // must reach that reader, however the log holds it.
    let resumed = harness
        .get_media(&addressing, after_fragment(&highest_seen))
        .await;
    assert_eq!(
        status(&resumed),
        200,
        "case {case:?}: resuming after fragment {highest_seen} expected HTTP 200, got {} ({})",
        status(&resumed),
        error_code(&resumed)
    );
    let answered = delivered_fragment_numbers(resumed.body());
    assert!(
        answered.contains(&number.to_string()),
        "case {case:?}: resuming after fragment {highest_seen} must hand over fragment \
         {number}, minted after it; it answered {answered:?}"
    );

    // And a read after the NEWEST number minted has nothing left to deliver, even though that
    // fragment sits at a lower index than one captured later.
    let newest = number.to_string();
    let past_the_end = harness.get_media(&addressing, after_fragment(&newest)).await;
    assert_eq!(
        status(&past_the_end),
        200,
        "case {case:?}: reading after fragment {newest} expected HTTP 200, got {} ({})",
        status(&past_the_end),
        error_code(&past_the_end)
    );
    let answered = delivered_fragment_numbers(past_the_end.body());
    assert!(
        answered.is_empty(),
        "case {case:?}: reading after the newest fragment {newest} must answer no chunk, \
         got {answered:?}"
    );
}
