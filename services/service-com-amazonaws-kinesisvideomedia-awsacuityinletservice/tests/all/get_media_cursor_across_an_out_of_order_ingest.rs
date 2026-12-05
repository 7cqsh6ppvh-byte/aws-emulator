// SPDX-License-Identifier: CC0-1.0

//! A `GetMedia` continuation token held across an ingest that is not a plain append.
//!
//! The rule under test, one level above any single call:
//!
//! > A continuation token names a position in ONE stream's fragment log — the first
//! > fragment still to deliver — so the session a client resumes with it delivers exactly
//! > the chunks that follow the chunk whose framing carried the token in the log, answered
//! > in the order this operation documents for the stream it returns, by fragment number:
//! > it repeats none the earlier session already delivered and skips none between
//! > them (`GetMediaOutput$Payload`: "In the event your GetMedia call terminates, you can
//! > use this continuation token in your next request to get the next chunk where the last
//! > request terminated"). Every mutation of the log moves the token with it, because a
//! > mutation of a position-indexed log renumbers the positions behind it: a fragment the
//! > ingest plane takes in CAPTURE order lands inside the log — a reconnecting producer's
//! > session legitimately names instants an earlier session already covered — and a
//! > fragment the per-stream ceiling evicts leaves it, and a token that was not moved with
//! > the fragments either one shifted would resume at a different chunk than the one it was
//! > minted for.
//!
//! The rows span what the rule generalises over: how much media the log holds when the
//! token is handed out (one chunk, three, five, a log at its per-stream ceiling), WHERE the
//! arriving fragment's capture instant puts it (before every fragment held, on the same
//! instant as one of them, between two of them, at the end — the plain append an in-order
//! producer makes), and how many fragments the reconnecting session produces (one, two at
//! either end of the log). Every cursor the first read handed out is resumed, not just the
//! last one, so the rows cover a token held at every position in the log.
//!
//! Every answer is read over the wire through the router the production emulator mounts;
//! the fragments are produced through the ingest plane's own state writer
//! (`ingest_fragment`), which is the one write that takes a fragment in capture order and
//! the one that bounds what a stream's log holds.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;

use media::ops::get_media::ID_TAGS;

use crate::control_plane_stream_reads::{error_code, status, Harness};
use crate::get_media::{in_fragment_number_order, read_kvs_tags, split_payload};

/// `numbers`, in the order a `GetMedia` payload answers the chunks carrying them: by
/// fragment number ([`in_fragment_number_order`]).
fn answered_in_number_order(numbers: &[String]) -> Vec<String> {
    in_fragment_number_order(numbers)
        .into_iter()
        .map(|at| numbers[at].clone())
        .collect()
}

/// The epoch instant every capture instant in this suite is laid out from.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// The two framing tags this suite reads (`GetMediaOutput$Payload`).
const FRAGMENT_NUMBER_TAG: &str = "AWS_KINESISVIDEO_FRAGMENT_NUMBER";
const CONTINUATION_TOKEN_TAG: &str = "AWS_KINESISVIDEO_CONTINUATION_TOKEN";

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

/// The media bytes of the fragment stored under `number`: distinct per fragment, so a
/// payload that served the wrong chunk cannot pass.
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

/// `StartSelector` for a read that resumes on `token`.
fn continuation(token: &str) -> serde_json::Value {
    serde_json::json!({
        "StartSelectorType": "CONTINUATION_TOKEN",
        "ContinuationToken": token,
    })
}

/// One row: the capture instants (as milliseconds after [`BASE_MILLIS`]) the producer's
/// first session writes, and the ones a RECONNECTING session writes after a reader has been
/// handed a cursor for every chunk the first session left.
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
            case: "the arriving capture is older than every chunk held",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[0],
        },
        Row {
            case: "the arriving capture lands between two chunks held",
            first_session: &[10_000, 20_000, 30_000],
            reconnected_session: &[25_000],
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
/// element by scanning for it: nothing is assumed about WHICH chunks the payload carries, so
/// a payload that delivered the wrong ones is reported as the numbers it carried.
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

/// RULE: a continuation token keeps naming the fragment it was minted for when a
/// reconnecting producer's session has a fragment taken into the log ahead of it, so the
/// resumed session delivers exactly the chunks that follow the chunk which carried the
/// token — repeating none of them and skipping none.
#[tokio::test]
async fn a_cursor_keeps_naming_its_fragment_across_an_out_of_order_ingest() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let harness = Harness::new();
        let name = format!("cursor-order-probe-{index}");
        harness.create_stream(&name).await;
        let addressing = serde_json::json!({ "StreamName": name });

        // The first session's media, written in capture order: the log it leaves is the
        // order that producer wrote it in. Each entry is (fragment number, capture offset).
        let mut captured: Vec<(usize, u64)> = Vec::new();
        for offset in row.first_session {
            let number = captured.len() + 1;
            produce(&harness, case, &name, number, *offset);
            captured.push((number, *offset));
        }

        // One read of the whole log: every chunk carries the token that resumes after it.
        let first = harness.get_media(&addressing, earliest()).await;
        assert_eq!(
            status(&first),
            200,
            "case {case:?}: the first read expected HTTP 200, got {} ({})",
            status(&first),
            error_code(&first)
        );
        let held: Vec<Vec<u8>> = captured
            .iter()
            .map(|(number, _)| chunk_bytes(*number))
            .collect();
        let cursors: Vec<(String, String)> = split_payload(
            &format!("{case}: the first read"),
            first.body(),
            &as_slices(&held),
        )
        .iter()
        .map(|chunk| {
            (
                chunk.tag(FRAGMENT_NUMBER_TAG),
                chunk.tag(CONTINUATION_TOKEN_TAG),
            )
        })
        .collect();
        assert_eq!(
            cursors.len(),
            captured.len(),
            "case {case:?}: expected one cursor per held chunk, got {cursors:?}"
        );

        // The reconnecting session, whose capture instants may name instants the first
        // session already covered.
        for offset in row.reconnected_session {
            let number = captured.len() + 1;
            produce(&harness, case, &name, number, *offset);
            captured.push((number, *offset));
        }

        // The log as it must be now: ordered by capture instant, with the fragments of one
        // instant in the order they were received (a stable sort of the receive order).
        let mut log_order = captured.clone();
        log_order.sort_by_key(|(_, offset)| *offset);
        let in_the_log: Vec<String> = log_order
            .iter()
            .map(|(number, _)| number.to_string())
            .collect();
        // And the order a payload answers that run in: by fragment number, which is the
        // order `GetMedia` documents for the stream it returns.
        let expected_order: Vec<String> = answered_in_number_order(&in_the_log);
        let whole = harness.get_media(&addressing, earliest()).await;
        assert_eq!(
            status(&whole),
            200,
            "case {case:?}: reading the whole log expected HTTP 200, got {} ({})",
            status(&whole),
            error_code(&whole)
        );
        let answered = delivered_fragment_numbers(whole.body());
        assert_eq!(
            answered, expected_order,
            "case {case:?}: expected the log answered in fragment-number order \
             {expected_order:?}, got {answered:?}"
        );

        // Every token the first read handed out still names its own fragment: the session it
        // resumes delivers the chunks that follow that one IN THE LOG — the run a cursor
        // names — and nothing else, answered in fragment-number order.
        for (own_number, token) in &cursors {
            let resumes_after = in_the_log
                .iter()
                .position(|number| number == own_number)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the log must still hold fragment {own_number}")
                });
            let expected: Vec<String> = answered_in_number_order(&in_the_log[resumes_after + 1..]);
            let resumed = harness.get_media(&addressing, continuation(token)).await;
            assert_eq!(
                status(&resumed),
                200,
                "case {case:?}: resuming after fragment {own_number} expected HTTP 200, \
                 got {} ({})",
                status(&resumed),
                error_code(&resumed)
            );
            let answered = delivered_fragment_numbers(resumed.body());
            assert_eq!(
                answered, expected,
                "case {case:?}: the cursor handed out with fragment {own_number} must resume \
                 with the fragments after it in the log ({expected:?}), got {answered:?}"
            );
            // And the media bytes delivered are those fragments' own, in that order: the
            // framing alone would not catch a chunk served under another's number.
            let media: Vec<Vec<u8>> = expected
                .iter()
                .map(|number| {
                    chunk_bytes(number.parse().expect("a decimal fragment number"))
                })
                .collect();
            split_payload(
                &format!("{case}: resume after fragment {own_number}"),
                resumed.body(),
                &as_slices(&media),
            );
        }
    }
}

/// RULE (the same one, where the log is also EVICTING): a log at its per-stream ceiling
/// drops a fragment to make room for the arriving one, and a cursor the reader already holds
/// still resumes with the fragments the log holds after the chunk that carried it — the
/// eviction renumbers the cursors behind the gap it closed, exactly as the capture-order
/// insert renumbers the ones behind it.
#[tokio::test]
async fn a_cursor_survives_an_out_of_order_ingest_at_the_log_ceiling() {
    let ceiling = media::state::MAX_STORED_FRAGMENTS_PER_STREAM;
    let case = "a log at its ceiling takes a capture older than all of it";
    let harness = Harness::new();
    let name = "cursor-ceiling-probe";
    let arn = harness.create_stream(name).await;
    let addressing = serde_json::json!({ "StreamName": name });

    // Fill the log exactly to its ceiling, leaving room BEFORE the first capture instant.
    for number in 1..=ceiling {
        produce(&harness, case, name, number, 1_000 * number as u64);
    }

    // One cursor per chunk the log holds, handed out before anything moves.
    let first = harness.get_media(&addressing, earliest()).await;
    assert_eq!(
        status(&first),
        200,
        "case {case:?}: the first read expected HTTP 200, got {} ({})",
        status(&first),
        error_code(&first)
    );
    let held: Vec<Vec<u8>> = (1..=ceiling).map(chunk_bytes).collect();
    let cursors: Vec<String> = split_payload(
        &format!("{case}: the first read"),
        first.body(),
        &as_slices(&held),
    )
    .iter()
    .map(|chunk| chunk.tag(CONTINUATION_TOKEN_TAG))
    .collect();
    assert_eq!(
        cursors.len(),
        ceiling,
        "case {case:?}: expected one cursor per held chunk, got {}",
        cursors.len()
    );

    // A fragment captured before every one held: it is taken at the oldest end, and the log
    // is already full, so the fragment behind it is what the ceiling evicts.
    let arriving = ceiling + 1;
    produce(&harness, case, name, arriving, 0);

    let order: Vec<String> = {
        let state = media::state::service_state(&*harness.engine).expect("the media store");
        let store = state.lock();
        store
            .log_by_arn(&arn)
            .map(|log| {
                log.fragments
                    .iter()
                    .map(|fragment| fragment.fragment_number.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut expected_order: Vec<String> = vec![arriving.to_string()];
    expected_order.extend((2..=ceiling).map(|number| number.to_string()));
    assert!(
        order == expected_order,
        "case {case:?}: expected the arriving fragment at the oldest end and the fragment \
         behind it evicted ({} fragment(s) starting {:?}), got {} starting {:?}",
        expected_order.len(),
        &expected_order[..expected_order.len().min(4)],
        order.len(),
        &order[..order.len().min(4)]
    );

    // (which cursor, the fragment numbers the session it resumes must deliver)
    let resumed_cases: Vec<(usize, Vec<String>)> = vec![
        // The cursor handed out with the chunk the eviction took: the log closed up behind
        // that fragment, so the cursor resumes with the fragment that followed it.
        (0, (2..=ceiling).map(|n| n.to_string()).collect()),
        // One in the middle of the log, and the last one — which resumes at the end of the
        // log, where nothing is left to send: the fragment that arrived was captured before
        // it, so it sits behind that cursor and not after it.
        (
            ceiling / 2,
            (ceiling / 2 + 2..=ceiling).map(|n| n.to_string()).collect(),
        ),
        (ceiling - 1, Vec::new()),
    ];

    for (cursor_at, expected) in resumed_cases {
        let token = cursors
            .get(cursor_at)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the read handed out cursor {cursor_at}"));
        let resumed = harness.get_media(&addressing, continuation(&token)).await;
        assert_eq!(
            status(&resumed),
            200,
            "case {case:?}: resuming on cursor {cursor_at} expected HTTP 200, got {} ({})",
            status(&resumed),
            error_code(&resumed)
        );
        let answered = delivered_fragment_numbers(resumed.body());
        assert!(
            answered == expected,
            "case {case:?}: the cursor handed out with chunk {cursor_at} must resume with \
             {} fragment(s) starting {:?}, got {} starting {:?}",
            expected.len(),
            &expected[..expected.len().min(4)],
            answered.len(),
            &answered[..answered.len().min(4)]
        );
    }
}
