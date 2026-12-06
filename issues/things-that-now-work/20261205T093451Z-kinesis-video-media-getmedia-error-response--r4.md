Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: ef4fac38653be5a87ec989230a28ba5f390c7e47

# Neither modelled throttling error is reachable: GetMedia's documented five-calls-per-second-per-stream rate is never metered

_Filed: 2026-12-05T09:34:51Z_
_Operation: GetMedia | Class: error-response_

> _Note: this issue was identified against the code base at commit `ef4fac38653be5a87ec989230a28ba5f390c7e47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetMedia` declares two throttling classes, `ClientLimitExceededException` and `ConnectionLimitExceededException`, and the operation's own documentation states the rate they are declared for ("A client can call GetMedia up to five times per second per stream"). The handler never constructs either variant: the only refusals it can produce are `InvalidArgumentException`, `ResourceNotFoundException`, `InvalidEndpointException` and the unmodelled `AccessDeniedException` / `InternalFailure`, so no call rate — however high — is ever refused, and the remedy the class itself documents ("Try making the call later") is a path a client can never exercise against this emulator.

This is not behaviour the crate declined silently: the handler's own module doc ADMITS the gap and says it is tracked elsewhere ("The throttling (`ClientLimitExceededException`, `ConnectionLimitExceededException`) behaviours ... are not modelled here and are filed as their own gap issues"), and no such issue exists for this service — the backlog for kinesis-video-media carries no throttling issue at all. Nor is the mechanism new to the tree: `services/common` — already a dependency of this crate, used by this very handler for `validation` and `data_plane_addressing` — owns "The ONE token bucket an emulated service meters a caller-driven request rate with", the same reading two other emulated services' published rates are metered through.

Scope note: this issue is ONLY about the two throttling classes. The third class that doc paragraph names, `NotAuthorizedException`, is deliberately out of scope here — this crate answers an IAM refusal with `AccessDeniedException` (403) and words an unplaceable continuation token as `InvalidArgumentException` by two already-FIXED issues (20261108T015727Z, 20261031T070053Z), and nothing here asks to reverse either.

## Evidence

The modelled rule, from the operation's own documentation — smithy_query(query="doc", shape="GetMedia"):

    <p>The following limits apply when using the <code>GetMedia</code> API:</p>
    <li><p>A client can call <code>GetMedia</code> up to five times per second per stream.</p></li>

The class declared for exceeding it — smithy_query(query="doc", shape="ClientLimitExceededException"):

    Kinesis Video Streams has throttled the request because you have exceeded the limit of allowed client calls. Try making the call later.

and smithy_query(query="doc", shape="ConnectionLimitExceededException"):

    Kinesis Video Streams has throttled the request because you have exceeded the limit of allowed client connections.

Both are bound to this operation — smithy_query(query="operation", operation="GetMedia") lists `ClientLimitExceededException (HTTP 400)` and `ConnectionLimitExceededException (HTTP 400)` — and both variants exist in the generated error channel, services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:162-168:

    pub enum GetMediaErrorModeled {
        ClientLimitExceededException(ClientLimitExceededException),
        ConnectionLimitExceededException(ConnectionLimitExceededException),

Nothing constructs either one. `grep -n 'ClientLimitExceeded|ConnectionLimitExceeded'` over the whole crate returns only the generated shape declarations (src/ops/types/get_media_types.rs:38-46), the enum variants above, and the two DOC lines quoted next — no constructor, no call site, no test. The handler's only refusal constructors are src/ops/get_media.rs:191 (`invalid_argument`), :228 (`invalid_fragment_number`), :239 (`resource_not_found`) and :250 (`invalid_endpoint`).

The handler's own admission of the gap — src/ops/get_media.rs:29-35:

    //! Where this emulator stops short of the real service, it stops honestly: a real
    //! `GetMedia` holds the connection open and keeps streaming new fragments, while this
    //! one ends the session at the newest fragment persisted when the call arrived and
    //! hands back the token that resumes there. The throttling
    //! (`ClientLimitExceededException`, `ConnectionLimitExceededException`) behaviours, and the
    //! stream-level/expired-token refusal the modelled `NotAuthorizedException` (401) carries,
    //! are not modelled here and are filed as their own gap issues.

and the same file repeating the two sentences it never answers — src/ops/get_media.rs:131-135:

    //! * `ClientLimitExceededException` (HTTP 400) — Kinesis Video Streams has throttled the
    //!   request because you have exceeded the limit of allowed client calls. Try making the call
    //!   later.
    //! * `ConnectionLimitExceededException` (HTTP 400) — Kinesis Video Streams has throttled the
    //!   request because you have exceeded the limit of allowed client connections.

The metering this crate does not reach for, which the tree already states once — services/common/src/token_bucket.rs:3-12:

    //! The ONE token bucket an emulated service meters a caller-driven request rate with.
    ...
    //! Two services asked whether a request is admitted must
    //! not answer differently, and a second hand-written copy of the arithmetic is also a second
    //! chance to get the refill or the cap wrong, so the bucket lives here once.

(`service_common` is already in this crate's dependency set and is called from this handler, e.g. src/ops/get_media.rs:333 `::service_common::validation::rendered_record` and src/service/addressing.rs:107 `::service_common::data_plane_addressing::reached_emulator_endpoint`.)

Test coverage: none. No suite under tests/all/ sends a burst of reads — the GetMedia suites (get_media.rs, get_media_now_selector.rs, get_media_timestamp_cursor.rs, get_media_fragment_number_order.rs, get_media_session_error_tags.rs, get_media_cursor_across_an_out_of_order_ingest.rs, media_plane_authorization.rs, media_store_unavailable.rs) each assert a single call's status/payload, and no test pins "a burst is served 200" with a stated reason, so nothing in the crate justifies the divergence.

## Steps to Reproduce

1. CreateStream "probe" on the Kinesis Video Streams control plane, then GetDataEndpoint(StreamName=probe, APIName=GET_MEDIA) for the announced read address.
2. POST /getMedia at that address with {"StreamName":"probe","StartSelector":{"StartSelectorType":"EARLIEST"}} twenty times in rapid succession (well above the documented five calls per second for the one stream), from one signed caller.
3. Observe every one of the twenty calls answered 200 with a payload: no response carries HTTP 400 with x-amzn-errortype ClientLimitExceededException or ConnectionLimitExceededException, so the documented "Try making the call later" retry path is unreachable.
4. Confirm in the source that this is by omission rather than by a chosen bound: grep the crate for ClientLimitExceeded / ConnectionLimitExceeded — the only hits are the generated shapes (src/ops/types/get_media_types.rs:38-46), the two enum variants (src/ops/get_media.rs:163-164) and the doc lines at src/ops/get_media.rs:29-35 and :131-135 that admit the gap; no code path constructs either error.
