Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 675b59692446da2e6263c7d04dbaba6986509e4a

# The media-log write (mint a fragment number, store the fragment) is implemented twice in state.rs — put_fragment and ingest_fragment — and the copies have already drifted on fragment placement and on the store ceiling

_Filed: 2026-11-29T11:00:26Z_
_Operation: GetMedia | Class: maintainability_

> _Note: this issue was identified against the code base at commit `675b59692446da2e6263c7d04dbaba6986509e4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Appending one fragment to a stream's media log is written out twice in this crate's state module:

- `put_fragment` (src/state.rs:366-386): resolve the registered stream, `log_mut`, mint `next_fragment_number`, build a `Fragment`, `fragments.push(...)`.
- `ingest_fragment` (src/state.rs:417-468): the same four steps, then the capture-order PLACEMENT (`rposition` + `insert`), the store ceiling (`drop_oldest_beyond_the_ceiling`), the cursor pruning (`forget_cursors_behind_the_log`) and the archive propagation.

The copies have already drifted on the two rules GetMedia depends on:

1. Placement. `MediaStream::fragments` declares the log's invariant — "The fragments this log still holds, oldest first … so the index of a fragment in this vector IS the stream cursor", kept by the ingest plane's capture-order insert (src/state.rs:72-81). `put_fragment` pushes at the END regardless of `producer_timestamp` (src/state.rs:379), so it can build a log GetMedia's timestamp cursor is documented to walk in order and which `ingest_fragment` could never produce.
2. The ceiling. `ingest_fragment`'s own doc claims the bound is applied "at the one site that grows it" (src/state.rs:409-412), but `put_fragment` also grows `stream.fragments` and applies neither `drop_oldest_beyond_the_ceiling` nor `forget_cursors_behind_the_log` — so MAX_STORED_FRAGMENTS_PER_STREAM / MAX_STORED_MEDIA_BYTES_PER_STREAM hold on one writer and not on the other.

One writer, called by both, removes the drift: `ingest_fragment` already contains everything `put_fragment` does. This is a maintainability finding only — every response and every existing test stays as it is (see the test note in the evidence) — and it is distinct from the fixed maintainability issue 20261123T060903Z, which was about the "does this address serve the addressed stream?" rule being written once per route.

## Evidence

Copy 1 — services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/state.rs:366-386 (`put_fragment`):

    pub fn put_fragment<Eng: Send + Sync + 'static>(...) -> Option<String> {
        let (name, arn) = registered_stream(engine, stream_name, stream_arn)?;
        let stream = self.log_mut(&arn, &name);
        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        stream.fragments.push(Fragment {
            fragment_number: fragment_number.clone(),
            producer_timestamp,
            server_timestamp,
            chunk,
        });
        Some(fragment_number)
    }

Copy 2 — src/state.rs:417-455 (`ingest_fragment`), the same mint-and-store followed by the rules the first copy lacks:

        let registered = registered_stream_record(engine, stream_name, stream_arn)?;
        let stream = self.log_mut(&registered.arn, &registered.name);
        let fragment_number = stream.next_fragment_number.to_string();
        stream.next_fragment_number += 1;
        ...
        let position = stream
            .fragments
            .iter()
            .rposition(|held| held.producer_timestamp <= produced.producer_timestamp)
            .map_or(0, |last| last + 1);
        stream.fragments.insert(position, Fragment { ... });
        drop_oldest_beyond_the_ceiling(stream, position);
        self.forget_cursors_behind_the_log(&registered.arn);

The invariant the first copy can break — src/state.rs:72-81:

    /// The fragments this log still holds, oldest first. `GetMedia` emits a contiguous
    /// run of these, so the index of a fragment in this vector IS the stream cursor.
    ///
    /// The ingest plane ([`crate::service::put_media`]) keeps it so within one session …
    /// while a fragment of a NEW session … takes its place in this order where it
    /// is written

The claim that only one site grows the log, which the first copy contradicts — src/state.rs:409-412:

    /// What one stream HOLDS is bounded here, at the one site that grows it: this
    /// emulator keeps a stream's media in memory and a producer may ingest for as long as
    /// the emulator runs, so once a log is at
    /// [`MAX_STORED_FRAGMENTS_PER_STREAM`] or [`MAX_STORED_MEDIA_BYTES_PER_STREAM`] the

and the module doc that names the duplication — src/state.rs:30-32:

    //! [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::put_fragment`] is the
    //! media-log half of it, which a test seeding only this plane calls.

Test coverage, and why one writer leaves it unchanged: `put_fragment` is reached only from tests — tests/all/get_media.rs:200 (`seed`, stamps from `producer_millis(index)`/`server_millis(index)`, strictly increasing), tests/all/get_media.rs:623, tests/all/get_media.rs:1002 (two writes at the same instant `at(BASE_MILLIS)`, asserted to land "in write order", which the capture-order insert also produces because it places a fragment AFTER every fragment captured at the same instant — src/state.rs:428-434), tests/all/get_media_timestamp_cursor.rs:146 (both the selector's field and the decoy field are non-decreasing per src/../get_media_timestamp_cursor.rs:357-371), tests/all/control_plane_stream_reads.rs:191 and tests/all/put_media_after_a_dropped_log.rs:165 (one chunk per stream). No seeding is out of capture order and no seeded log approaches MAX_STORED_FRAGMENTS_PER_STREAM (1024) or MAX_STORED_MEDIA_BYTES_PER_STREAM, so routing `put_fragment` through the same writer `ingest_fragment` uses changes no stored order, no response and no assertion; `ingest_fragment` itself stays covered by tests/all/put_media_ingest.rs, put_media_log_time_order.rs, put_media_reconnecting_producer.rs and put_media_at_the_log_ceiling.rs.

## Steps to Reproduce

1. Open services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/state.rs:366-386 and :417-468 side by side: both resolve the registered stream, call `log_mut`, mint `next_fragment_number.to_string()`, increment it and store a `Fragment`.
2. Note the drift: the first stores with `fragments.push` and no ceiling; the second computes a capture-order `position`, `insert`s there, then calls `drop_oldest_beyond_the_ceiling` and `forget_cursors_behind_the_log`.
3. Read src/state.rs:409-412 ("bounded here, at the one site that grows it") and src/state.rs:72-81 (the log is "oldest first" and its index IS the cursor) — both rules hold for the second copy only.
4. Grep the crate for `put_fragment`: no `src/` caller, only the test seeds listed in the evidence, so the two writers can keep drifting without any build failure.
