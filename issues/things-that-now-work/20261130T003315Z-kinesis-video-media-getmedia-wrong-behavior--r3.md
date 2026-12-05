Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: cbd76c4f67d4753494c211f79996425f9f0c72ea

# GetMedia emits its chunks in log (capture) order, so the payload's fragment numbers can run out of order — the operation's own documentation says the returned stream is "in order by fragment number"

_Filed: 2026-11-30T00:33:15Z_
_Operation: GetMedia | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `cbd76c4f67d4753494c211f79996425f9f0c72ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetMedia`'s documented contract for the returned stream is an ORDER: "Kinesis Video Streams then returns a stream of chunks in order by fragment number." The handler instead emits the chunks in the order they sit in the stream's fragment vector, and that vector is ordered by PRODUCER CAPTURE INSTANT, not by fragment number: `ingest_fragment` mints the number in WRITE order (`next_fragment_number`, incremented per ingest) but INSERTS the fragment at the position its `producer_timestamp` names.

So as soon as a producer session is accepted whose capture instants fall inside the span the log already covers — which this crate explicitly supports, because a reconnecting RELATIVE session legitimately restarts its timecodes at 0 — a later-numbered fragment sits at a lower index than an earlier-numbered one, and the payload delivers them in that order. With two fragments already held (numbers 1 and 2, captured at t and t+10s) and a third session submitting one Cluster captured at t+5s (number 3), the log is [1, 3, 2] and an EARLIEST read answers chunks whose `AWS_KINESISVIDEO_FRAGMENT_NUMBER` tags read "1", "3", "2". A client that stitches chunks by the documented ordering, or that treats the last chunk's number as the newest fragment it has seen, reads the stream out of order.

This is not a request to undo the capture-ordered log (which a previously fixed issue introduced so that timestamp cursors resolve against a time-ordered vector) or to change cursor resolution: the defect is that the sequence of chunks written into the payload can disagree with the one ordering the operation's documentation states for it. The crate's own test suite asserts the documented property in prose — "GetMedia answers the contiguous run of PERSISTED fragments that begins at the position its StartSelector names, in fragment order" — while a sibling suite pins the opposite for exactly this scenario.

## Evidence

The modelled contract (smithy_query(query="doc", shape="GetMedia")), quoted verbatim, and carried into the handler's own contract block at services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:82:

    //! Kinesis Video Streams then returns a stream of chunks in order by fragment number. You

What the handler actually emits — the log slice, in index order — src/ops/get_media.rs:952-966:

        if let Some(fragments) = emitted {
            for (fragment, token) in fragments.iter().zip(&tokens) {
                let server_millis = crate::state::epoch_millis(fragment.server_timestamp);
                payload.extend_from_slice(&fragment.chunk);
                payload.extend_from_slice(&kvs_tags_element(
                    &fragment.fragment_number,
                    ...

Why index order is not fragment-number order — the number is minted in WRITE order while the fragment is INSERTED in CAPTURE order — src/state.rs:429-430 and :438-451:

        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        ...
        let position = stream
            .fragments
            .iter()
            .rposition(|held| held.producer_timestamp <= produced.producer_timestamp)
            .map_or(0, |last| last + 1);
        stream.fragments.insert(
            position,
            Fragment {
                fragment_number: fragment_number.clone(),
                ...

and the field doc that makes index order the emission order — src/state.rs:72-73:

    /// The fragments this log still holds, oldest first. `GetMedia` emits a contiguous
    /// run of these, so the index of a fragment in this vector IS the stream cursor.

The crate's own statement of the documented property — tests/all/get_media.rs:6-8:

    //! The rule under test: `GetMedia` answers the contiguous run of PERSISTED fragments
    //! that begins at the position its `StartSelector` names, in fragment order, each
    //! chunk followed by the Matroska `Tags` element carrying that chunk's

(and tests/all/get_media.rs:340, "EARLIEST delivers every persisted chunk, in fragment order") — which only holds for that suite because every fragment there is seeded in increasing capture order.

Test coverage: the opposite is currently PINNED for the reconnecting-session case. tests/all/put_media_log_time_order.rs:613-620 establishes the log [BASE, newest-5_000, newest] — i.e. fragment numbers 1, 3, 2 — because `stored` reads the log in log order (tests/all/put_media_log_time_order.rs:177-179: "The fragments this service's media log holds for the stream `arn` names, in log order, as `(fragment number, ...)`"), and :691-700 asserts the delivered chunks equal that log-ordered list:

        let expected: Vec<(String, u64)> = held[read.expected_start..]
            .iter()
            .map(|(number, millis, _)| (number.clone(), *millis))
            .collect();
        assert_eq!(
            delivered, expected,

That suite's STATED reason (tests/all/put_media_log_time_order.rs:579-583) justifies only completeness, not the ordering — "so no fragment stamped at or after that instant is left undelivered — which holds because a session naming instants the log already covers has its fragments placed at those instants, leaving the log in capture order" — and says nothing about the documented "in order by fragment number". No test anywhere asserts the fragment numbers of a payload are non-decreasing.

## Steps to Reproduce

1. CreateStream "probe" on the Kinesis Video Streams control plane, then GetDataEndpoint(StreamName=probe, APIName=PUT_MEDIA) and GetDataEndpoint(StreamName=probe, APIName=GET_MEDIA) for the two announced addresses.
2. POST /putMedia at the ingest address with `x-amzn-stream-name: probe`, `x-amzn-fragment-timecode-type: ABSOLUTE`, a declared `x-amz-content-sha256`, and a container whose two Clusters carry Timestamp = 1700000000000 and 1700000010000. Observe PERSISTED for fragment numbers 1 and 2.
3. POST /putMedia again, same headers, with one Cluster carrying Timestamp = 1700000005000 — inside the span already held, which this plane accepts across sessions. Observe PERSISTED for fragment number 3; `ingest_fragment` inserts it between the two held fragments, so the log is [1, 3, 2].
4. POST /getMedia at the read address with {"StreamName":"probe","StartSelector":{"StartSelectorType":"EARLIEST"}}.
5. Read each chunk's AWS_KINESISVIDEO_FRAGMENT_NUMBER tag out of the payload in the order the chunks appear.
6. Observe "1", "3", "2" — the returned stream of chunks is not in order by fragment number, which is the order the operation's documentation states for it.
