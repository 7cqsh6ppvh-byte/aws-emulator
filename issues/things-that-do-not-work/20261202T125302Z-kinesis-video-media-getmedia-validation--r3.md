Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 7e92ff616e3b3d3248cea4d4a62006ee9cb514f2

# GetMedia's NOW start selector resolves to the LAST element of the capture-ordered log, contradicting the same handler's own statement that "the latest chunk on the stream" is the greatest SERVER stamp

_Filed: 2026-12-02T12:53:02Z_
_Operation: GetMedia | Class: validation_

> _Note: this issue was identified against the code base at commit `7e92ff616e3b3d3248cea4d4a62006ee9cb514f2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartSelectorType`'s documentation says "NOW - Start with the latest chunk on the stream." The handler resolves NOW as the last INDEX of the stream's fragment vector (`fragments.len().saturating_sub(1)`). But this crate states, in this very file and in `state.rs`, that the vector is ordered by PRODUCER CAPTURE instant and that the chunk the service received most recently can sit at ANY index — which is exactly why the `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW` computation 120 lines below takes the MAXIMUM server stamp over the whole log instead of the stamp of the last element, with a comment that quotes the same phrase ("The latest chunk on the stream") and reads it the opposite way.

So one file reads one quoted sentence two ways. After an ingest the crate explicitly supports — a reconnecting producer session whose capture instants fall inside the span the log already covers, which `ingest_fragment` INSERTS rather than appends — a NOW read starts at the last-CAPTURED fragment while the last-RECEIVED fragment (the "latest chunk") sits at a lower index and is delivered by no NOW read at all. If the arriving fragment is captured before everything held, it lands at index 0 and NOW still answers the old tail.

The same response then contradicts itself: the single chunk a NOW read delivers carries `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW` = (greatest server stamp in the log) - (this chunk's server stamp), which is non-zero — i.e. the handler simultaneously claims this chunk is the latest chunk on the stream (that is what NOW selected) and reports that it is N milliseconds behind the latest chunk on the stream.

This is the NOW residue of the fixed SERVER_TIMESTAMP/`MILLIS_BEHIND_NOW` issue (20261126T183856Z), whose fix replaced `fragments.last()` with `.max()` for the newest server stamp but left the NOW arm reading the log as if its index order were receive order. Nothing here asks to reverse the capture-ordered log.

## Evidence

The modelled sentence — smithy_query(query="doc", shape="StartSelector", member="StartSelectorType"):

    <p>NOW - Start with the latest chunk on the stream.</p>

How the handler resolves it — services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:793-795:

                // "NOW - Start with the latest chunk on the stream." An empty stream
                // has no chunk at all, so the cursor sits at its end.
                "NOW" => SessionStart::At(fragments.len().saturating_sub(1)),

How the SAME FILE reads the SAME phrase, 120 lines later — src/ops/get_media.rs:919-928:

            // "The latest chunk on the stream" is the one the service received most
            // recently, so it is the GREATEST server stamp the log carries and not the
            // stamp of its last element: the log is held in capture order
            // ([`crate::state::MediaStream::fragments`]), so the fragment received last
            // can sit at any index.
            let newest_server_millis = fragments
                .iter()
                .map(|fragment| crate::state::epoch_millis(fragment.server_timestamp))
                .max()
                .unwrap_or_default();

The state module states the same rule, and states the remedy the timestamp arm already applies — src/state.rs:82-87:

    /// Capture order is the only order this vector has, so the other stamp a fragment
    /// carries — the instant this service RECEIVED it — does not run with the index: the
    /// fragment received last sits wherever its capture instant puts it. A reader
    /// resolving a cursor from that stamp takes the LOWEST index of the fragments it has
    /// to deliver, so the contiguous run it emits leaves none of them behind
    /// ([`crate::ops::get_media`]).

The writer that makes index order ≠ receive order — src/state.rs:578-582 (inside `ingest_fragment`):

        let position = stream
            .fragments
            .iter()
            .rposition(|held| held.producer_timestamp <= produced.producer_timestamp)
            .map_or(0, |last| last + 1);

And the tag the delivered chunk then carries — src/ops/get_media.rs:999-1003:

                    // "how far behind the chunk returned in the response is from the
                    // latest chunk on the stream". Never negative: the stamp it is
                    // measured from is the greatest the log carries, so no chunk's own
                    // stamp is after it.
                    newest_server_millis.saturating_sub(server_millis),

Test coverage: nothing pins the out-of-order NOW case. Every NOW row is seeded with stamps increasing in both dimensions, so last index and greatest server stamp coincide — tests/all/control_plane_stream_reads.rs:321-323 (`("NOW", &chunks[produced.saturating_sub(1)..])`) seeds through `Harness::produce`, which writes `at(millis)` / `at(millis + 100)` with `millis = BASE_MILLIS + index * FRAGMENT_SPACING_MILLIS` (tests/all/control_plane_stream_reads.rs:188-198), and tests/all/get_media.rs:438-442 pins NOW to `vec![3]` over a strictly increasing seed. The suite that DOES build an out-of-order log — tests/all/get_media_cursor_across_an_out_of_order_ingest.rs:141-156, whose `produce` writes `producer_timestamp: at(BASE_MILLIS + offset)` out of order while `server_timestamp: at(BASE_MILLIS + 1_000_000 + number)` follows receive order — only ever reads with EARLIEST and CONTINUATION_TOKEN (tests/all/get_media_cursor_across_an_out_of_order_ingest.rs:66-76).

## Steps to Reproduce

1. CreateStream "probe" on the Kinesis Video Streams control plane, then GetDataEndpoint(StreamName=probe, APIName=PUT_MEDIA) and GetDataEndpoint(StreamName=probe, APIName=GET_MEDIA).
2. POST /putMedia at the ingest address with `x-amzn-stream-name: probe`, `x-amzn-fragment-timecode-type: ABSOLUTE` and one Cluster captured at producer instant 1761000020000. Observe PERSISTED for fragment number 1 (server stamp s1 = now).
3. Wait a moment, then POST /putMedia again with one Cluster captured EARLIER, at producer instant 1761000010000 — accepted, because timecode ordering is only compared within one session. Observe PERSISTED for fragment number 2, whose server stamp s2 > s1. `ingest_fragment` inserts it at index 0, so the log is [fragment 2 (captured earlier, received last), fragment 1].
4. POST /getMedia at the read address with {"StreamName":"probe","StartSelector":{"StartSelectorType":"NOW"}}.
5. Read the AWS_KINESISVIDEO_FRAGMENT_NUMBER and AWS_KINESISVIDEO_SERVER_TIMESTAMP tags out of the payload.
6. Observe the payload carries fragment 1 (server stamp s1) — the chunk received FIRST — while fragment 2, the chunk the service received most recently, is delivered by no NOW read; and observe that this supposedly-latest chunk reports AWS_KINESISVIDEO_MILLIS_BEHIND_NOW = s2 - s1 > 0, i.e. the same response says the chunk both is and is not the latest chunk on the stream.
