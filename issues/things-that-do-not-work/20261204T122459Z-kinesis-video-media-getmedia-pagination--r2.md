Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: eef7e438d6fe5ce2abe7e5bf3c10533c5189d77b

# GetMedia's FRAGMENT_NUMBER cursor resolves by log INDEX (index + 1), so a reader resuming "after fragment N" never receives a fragment minted later but captured earlier

_Filed: 2026-12-04T12:24:59Z_
_Operation: GetMedia | Class: pagination_

> _Note: this issue was identified against the code base at commit `eef7e438d6fe5ce2abe7e5bf3c10533c5189d77b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartSelectorType`'s documentation makes FRAGMENT_NUMBER a resumption cursor over fragment NUMBERS: "FRAGMENT_NUMBER - Start with the chunk after a specific fragment." The handler resolves it by finding the named fragment's INDEX in the stream's fragment vector and starting the session at `index + 1`, then delivering a contiguous run from there to the end of the log.

But this crate states, in `state.rs` and in the same `match` in `get_media.rs`, that the vector's only order is PRODUCER CAPTURE order while fragment numbers are minted in RECEIVE order (`ingest_fragment` increments `next_fragment_number` per ingest but INSERTS the fragment at the position its `producer_timestamp` names). So number order and index order diverge the moment a reconnecting producer session — which this crate explicitly supports — submits a Cluster captured inside the span the log already covers.

After such an ingest, a client that resumes with the highest fragment number it has seen is started at that fragment's index + 1, and every later-NUMBERED fragment sitting at a LOWER index is behind the cursor: it is delivered by no FRAGMENT_NUMBER read at all. Symmetrically, resuming after a high-numbered fragment that sits at a low index replays chunks with lower numbers. With the log [fragment 1 @ capture 10s, fragment 3 @ capture 20s, fragment 2 @ capture 30s], `AfterFragmentNumber="2"` resolves to index 3 and answers an EMPTY payload, while fragment 3 — minted after 2 — exists and is never served to that reader; `AfterFragmentNumber="3"` resolves to index 2 and answers fragment 2, a chunk minted BEFORE the one the caller named.

This is the FRAGMENT_NUMBER residue of the already-FIXED continuation-token issue (20261125T161431Z): that fix made the cursor store move with every log mutation (`insert_fragment` renumbers the cursors past the insert, so "the session it resumes delivers both and repeats neither"), and the timestamp arm beside this one explicitly takes the LOWEST index of the fragments it has to deliver for exactly this reason. The FRAGMENT_NUMBER arm alone still treats the log index as if it ran with the fragment number. Nothing here asks to reverse the capture-ordered log or to change the continuation-token path.

## Evidence

The modelled sentence — smithy_query(query="doc", shape="StartSelector", member="StartSelectorType"), also quoted in the handler's own comment:

    FRAGMENT_NUMBER - Start with the chunk after a specific fragment.

How the handler resolves it — services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:796-803:

                // "FRAGMENT_NUMBER - Start with the chunk AFTER a specific fragment."
                "FRAGMENT_NUMBER" => {
                    let after = selector.after_fragment_number.as_deref().unwrap_or_default();
                    match fragments
                        .iter()
                        .position(|fragment| fragment.fragment_number == after)
                    {
                        Some(index) => SessionStart::At(index + 1),

The SIBLING arm of the same `match`, which states the rule this arm breaks — src/ops/get_media.rs:830-840:

                // A session is a CONTIGUOUS run of the log to its end, so the cursor is
                // the LOWEST index of the fragments the read has to deliver — every
                // fragment stamped at or after the instant the cursor was resolved from.
                // The log is held in one order only, by the instant the producer captured
                // each fragment at ([`crate::state::MediaStream::fragments`]), so for the
                // OTHER stamp index order and stamp order need not agree: the first
                // fragment CARRYING the resolved stamp can sit behind one stamped later,
                // and starting there would leave that later-stamped fragment undelivered
                // by every read, and make a read of a later instant deliver more than a
                // read of an earlier one.

Why index order is not fragment-number order — the number is minted in receive order while the fragment is INSERTED in capture order — src/state.rs:569-570 and src/state.rs:578-582 (inside `ingest_fragment`):

        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        ...
        let position = stream
            .fragments
            .iter()
            .rposition(|held| held.producer_timestamp <= produced.producer_timestamp)
            .map_or(0, |last| last + 1);

The state module states the same rule, and the remedy the timestamp arm already applies — src/state.rs:82-87:

    /// Capture order is the only order this vector has, so the other stamp a fragment
    /// carries — the instant this service RECEIVED it — does not run with the index: the
    /// fragment received last sits wherever its capture instant puts it. A reader
    /// resolving a cursor from that stamp takes the LOWEST index of the fragments it has
    /// to deliver, so the contiguous run it emits leaves none of them behind
    /// ([`crate::ops::get_media`]).

The property the CONTINUATION_TOKEN path was given for the same scenario, which the fragment-number path does not get — src/state.rs:141-147 (`insert_fragment`):

    /// An insert renumbers the fragment at `index` and the ones behind it, as any insert
    /// into a position-indexed log does, so the cursors past that point are renumbered with
    /// them. A cursor sitting EXACTLY at `index` stays where it is: it names the first
    /// fragment still to deliver, the fragment just stored is now that one, and the one the
    /// cursor named follows it — so the session it resumes delivers both and repeats
    /// neither. That is also what hands a newly produced fragment to a reader whose cursor
    /// sits at the end of the log, where a session that delivered everything stops.

Test coverage: no test resumes a FRAGMENT_NUMBER read across an out-of-order ingest. Every FRAGMENT_NUMBER row is seeded strictly in increasing order, so index + 1 and "the next number" coincide — tests/all/get_media.rs:443-457:

        (
            "FRAGMENT_NUMBER after the first",
            serde_json::json!({"StartSelectorType": "FRAGMENT_NUMBER", "AfterFragmentNumber": "1"}),
            vec![1, 2, 3],
        ),
        (
            "FRAGMENT_NUMBER after the third",
            serde_json::json!({"StartSelectorType": "FRAGMENT_NUMBER", "AfterFragmentNumber": "3"}),
            vec![3],
        ),

and the ONE suite that builds an out-of-order log reads only EARLIEST and CONTINUATION_TOKEN — tests/all/get_media_cursor_across_an_out_of_order_ingest.rs:65-76:

    /// `StartSelector` for a read of the whole log.
    fn earliest() -> serde_json::Value {
        serde_json::json!({ "StartSelectorType": "EARLIEST" })
    }

    /// `StartSelector` for a read that resumes on `token`.
    fn continuation(token: &str) -> serde_json::Value {

(its `produce` writes `producer_timestamp: at(BASE_MILLIS + offset)` out of order while the minted number follows receive order, tests/all/get_media_cursor_across_an_out_of_order_ingest.rs:141-161 — exactly the log shape this issue reports, never read with FRAGMENT_NUMBER.)

## Steps to Reproduce

1. CreateStream "probe" on the Kinesis Video Streams control plane, then GetDataEndpoint(StreamName=probe, APIName=PUT_MEDIA) and GetDataEndpoint(StreamName=probe, APIName=GET_MEDIA) for the two announced addresses.
2. POST /putMedia at the ingest address with `x-amzn-stream-name: probe`, `x-amzn-fragment-timecode-type: ABSOLUTE`, a declared `x-amz-content-sha256`, and a container whose single Cluster carries Timestamp = 1761000010000. Observe PERSISTED for fragment number 1.
3. POST /putMedia again, same headers, with a single Cluster carrying Timestamp = 1761000030000. Observe PERSISTED for fragment number 2. The log is [1 @ 10s, 2 @ 30s].
4. POST /putMedia a third time (a reconnecting session, which this plane accepts because timecode ordering is compared only within one session) with a single Cluster carrying Timestamp = 1761000020000. Observe PERSISTED for fragment number 3; `ingest_fragment` inserts it at index 1, so the log is [1, 3, 2].
5. POST /getMedia at the read address with {"StreamName":"probe","StartSelector":{"StartSelectorType":"FRAGMENT_NUMBER","AfterFragmentNumber":"2"}} — the highest number a client that read EARLIEST last saw.
6. Observe an EMPTY payload: the cursor resolved to index 2 + 1 = 3, the end of the log, so fragment 3 — minted AFTER fragment 2 and still held — is delivered by no FRAGMENT_NUMBER read.
7. POST /getMedia with {"StreamName":"probe","StartSelector":{"StartSelectorType":"FRAGMENT_NUMBER","AfterFragmentNumber":"3"}} and read the AWS_KINESISVIDEO_FRAGMENT_NUMBER tags.
8. Observe the payload carries fragment number 2 — a chunk minted BEFORE the fragment the request named — so "start with the chunk after a specific fragment" both skips a later fragment and replays an earlier one.
