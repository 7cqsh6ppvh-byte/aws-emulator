// SPDX-License-Identifier: CC0-1.0

//! @op GetMedia
//!
//! Reads a contiguous run of a stream's persisted chunks and answers them as the
//! response payload, in the order this operation states for the stream it returns — by
//! fragment number — framed the way Kinesis Video Streams frames
//! them: each stored chunk is followed by the Matroska `Tags` element carrying that
//! chunk's `AWS_KINESISVIDEO_*` metadata, including the continuation token that resumes
//! the stream with the chunks of the session that follow it.
//!
//! Nothing here is canned: every byte of the payload, every fragment number and
//! timestamp, and every continuation token come from [`crate::state`], which the
//! producer path writes through
//! [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::put_fragment`](crate::state::ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::put_fragment).
//! The stream a request addresses is the Kinesis Video Streams control plane's
//! resource, resolved in its registry through
//! [`ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::resolve_stream`](crate::state::ComAmazonawsKinesisvideomediaAwsacuityinletserviceState::resolve_stream),
//! so a stream `CreateStream` made is readable here — with an empty payload until a
//! producer writes to it — and `ResourceNotFoundException` is only ever for an
//! identifier that registry does not hold.
//!
//! Before any of that, the call is AUTHORIZED: AWS decides at the IAM layer, ahead of the
//! operation, so this handler asks [`crate::service::authorization`] whether the caller's
//! identity-based policies allow `kinesisvideo:GetMedia` on the stream the request
//! addresses, and a caller they do not allow is refused `AccessDeniedException` (HTTP 403)
//! with nothing resolved and no media served.
//!
//! The call is METERED next, on the rate this operation publishes for itself: "A client can
//! call `GetMedia` up to five times per second per stream", a rate per STREAM, so it is
//! accounted on the stream the read addresses ([`crate::state::read_rate`]) once that stream
//! is resolved and before any media is served. A read past the capacity that rate refills is
//! refused with the class declared for exceeded client calls
//! (`ClientLimitExceededException`, 400), and one that arrives while the stream is already
//! answering as many sessions as it serves at once with the class declared for exceeded
//! client connections (`ConnectionLimitExceededException`, 400) — the two readings of that
//! one published figure. A refused read serves no media, mints no cursor and spends no
//! capacity.
//!
//! Where this emulator stops short of the real service, it stops honestly: a real
//! `GetMedia` holds the connection open and keeps streaming new fragments, while this
//! one ends the session at the newest fragment persisted when the call arrived and
//! hands back the token that resumes there. The
//! stream-level/expired-token refusal the modelled `NotAuthorizedException` (401) carries
//! is not modelled here and is filed as its own gap issue.
//!
//! A session that STOPS on an error reports it where `GetMediaOutput$Payload` says such an
//! error is reported — in the payload, as the `AWS_KINESISVIDEO_ERROR_CODE` /
//! `AWS_KINESISVIDEO_ERROR_ID` pair of the chunk framing — because the response of a
//! streaming operation has already been answered 200 by the time its media is produced.
//! A request this handler cannot place on the stream at all never starts a session, and is
//! still refused with the modelled error for it.
//!
//! A read that resolved its stream at an address announced for a DIFFERENT stream used the
//! wrong endpoint, which this handler refuses with the modelled `InvalidEndpointException`
//! (400) — the class whose own documentation carries the remedy, re-running
//! `GetDataEndpoint` and retrying at the endpoint it reports
//! ([`crate::service::wrong_endpoint`]).
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `GetMedia::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back.
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `GetMedia`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/smithy-model/com-amazonaws-kinesisvideomedia-awsacuityinletservice.json")
//! ```
//!
//! Use this API to retrieve media content from a Kinesis video stream. In the request, you
//! identify the stream name or stream Amazon Resource Name (ARN), and the starting chunk.
//! Kinesis Video Streams then returns a stream of chunks in order by fragment number. You
//! must first call the GetDataEndpoint API to get an endpoint. Then send the GetMedia
//! requests to this endpoint using the --endpoint-url parameter. When you put media data
//! (fragments) on a stream, Kinesis Video Streams stores each incoming fragment and related
//! metadata in what is called a "chunk." For more information, see PutMedia. The GetMedia
//! API returns a stream of these chunks starting from the chunk that you specify in the
//! request. The following limits apply when using the GetMedia API: A client can call
//! GetMedia up to five times per second per stream. Kinesis Video Streams sends media data
//! at a rate of up to 25 megabytes per second (or 200 megabits per second) during a
//! GetMedia session. If an error is thrown after invoking a Kinesis Video Streams media
//! API, in addition to the HTTP status code and the response body, it includes the
//! following pieces of information: x-amz-ErrorType HTTP header – contains a more specific
//! error type in addition to what the HTTP status code provides. x-amz-RequestId HTTP
//! header – if you want to report an issue to AWS, the support team can better diagnose the
//! problem if given the Request Id. Both the HTTP status code and the ErrorType header can
//! be utilized to make programmatic decisions about whether errors are retry-able and under
//! what conditions, as well as provide information on what actions the client programmer
//! might need to take in order to successfully try again. For more information, see the
//! Errors section at the bottom of this topic, as well as Common Errors.
//!
//! ## Input
//!
//! * `StartSelector` (StartSelector) **required** — Identifies the starting chunk to get from
//!   the specified stream.
//! * `StreamARN` (ResourceARN, len 1..1024, pattern
//!   ^arn:aws:kinesisvideo:[a-z0-9-]+:[0-9]+:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+$) — The ARN of the
//!   stream from where you want to get the media content. If you don't specify the streamARN,
//!   you must specify the streamName.
//! * `StreamName` (StreamName, len 1..256, pattern ^[a-zA-Z0-9_.-]+$) — The Kinesis video
//!   stream name from where you want to get the media content. If you don't specify the
//!   streamName, you must specify the streamARN.
//!
//! ## Output
//!
//! * `ContentType` (ContentType, len 1..128, pattern ^[a-zA-Z0-9_\.\-]+$) — The content type
//!   of the requested media.
//! * `Payload` (Payload, default "") **required** — The payload Kinesis Video Streams returns
//!   is a sequence of chunks from the specified stream. For information about the chunks, see
//!   . The chunks that Kinesis Video Streams returns in the GetMedia call also include the
//!   following additional Matroska (MKV) tags: AWS_KINESISVIDEO_CONTINUATION_TOKEN (UTF-8
//!   string) - In the event your GetMedia call terminates, you can use this continuation
//!   token in your next request to get the next chunk where the last request terminated.
//!   AWS_KINESISVIDEO_MILLIS_BEHIND_NOW (UTF-8 string) - Client applications can use this tag
//!   value to determine how far behind the chunk returned in the response is from the latest
//!   chunk on the stream. …
//!
//! ## Errors
//!
//! * `ClientLimitExceededException` (HTTP 400) — Kinesis Video Streams has throttled the
//!   request because you have exceeded the limit of allowed client calls. Try making the call
//!   later.
//! * `ConnectionLimitExceededException` (HTTP 400) — Kinesis Video Streams has throttled the
//!   request because you have exceeded the limit of allowed client connections.
//! * `InvalidArgumentException` (HTTP 400) — The value for this input parameter is invalid.
//! * `InvalidEndpointException` (HTTP 400) — Status Code: 400, Caller used wrong endpoint to
//!   write data to a stream. On receiving such an exception, the user must call
//!   GetDataEndpoint with AccessMode set to "READ" and use the endpoint Kinesis Video returns
//!   in the next GetMedia call.
//! * `NotAuthorizedException` (HTTP 401) — Status Code: 403, The caller is not authorized to
//!   perform an operation on the given stream, or the token has expired.
//! * `ResourceNotFoundException` (HTTP 404) — Status Code: 404, The stream with the given
//!   name does not exist.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `GetMediaError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-kinesisvideomedia-awsacuityinletservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetMediaError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.kinesisvideomedia#GetMedia")]
#[derive(Debug)]
pub enum GetMediaErrorModeled {
    ClientLimitExceededException(ClientLimitExceededException),
    ConnectionLimitExceededException(ConnectionLimitExceededException),
    InvalidArgumentException(InvalidArgumentException),
    InvalidEndpointException(InvalidEndpointException),
    NotAuthorizedException(NotAuthorizedException),
    ResourceNotFoundException(ResourceNotFoundException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_media::GetMediaError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all,
/// and what lets this IMPLEMENTED operation answer the two classes its model declares no
/// shape for: the `AccessDeniedException` IAM refuses a call with, and the
/// `InternalFailure` this emulator answers a fault of its own with.
pub type GetMediaError = crate::scaffolded::Scaffolded<GetMediaErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<GetMediaErrorModeled> for GetMediaError {
    fn from(modeled: GetMediaErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// `InvalidArgumentException` (HTTP 400) — "The value for this input parameter is
/// invalid": the request named no usable starting chunk or no usable stream identifier.
fn invalid_argument(message: impl Into<String>) -> GetMediaError {
    GetMediaErrorModeled::InvalidArgumentException(InvalidArgumentException {
        message: Some(message.into()),
    })
    .into()
}

/// The two input members a `GetMedia` names its stream in, as the model declares them
/// (`smithy_query(query="operation", operation="GetMedia")`): the identifiers this route
/// states the "exactly one of them" refusal in.
const STREAM_NAME_MEMBER: &str = "StreamName";

/// The ARN half of that pair. See [`STREAM_NAME_MEMBER`].
const STREAM_ARN_MEMBER: &str = "StreamARN";

/// The message a `StartSelector$ContinuationToken` this service never issued is refused
/// with: the one fixed sentence Kinesis Video Streams states when it cannot DECODE the
/// token a request presented.
///
/// A continuation token is an opaque value the service itself mints and encodes, so a token
/// it did not mint is a token it cannot decode, whatever text it carries. The whole message
/// is fixed: no part of it comes from the request or from this service's state, which is
/// what keeps a token and a stream name out of an error channel that states neither.
pub const UNDECODABLE_CONTINUATION_TOKEN_MESSAGE: &str = "Illegal embedded sign character";

/// `InvalidArgumentException` (HTTP 400) for a `StartSelector$AfterFragmentNumber` that
/// names no fragment on the stream the request addressed.
///
/// One condition — a fragment number the request carried that the stream's log does not
/// hold — stated in this family's ONE sentence for it, rendered where that sentence is
/// stated once for both read planes
/// ([`::service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::invalid_fragment_numbers_message`]),
/// exactly as a stream that is not there to serve is stated once for both. The sentence
/// carries the offending number as the REQUEST sent it and nothing this service's state
/// holds: not the stream's registered name, not its ARN, and not which fragments it does
/// hold, so a refusal tells a caller which of its own values missed the requirement and
/// nothing about the stream.
fn invalid_fragment_number(after: &str) -> GetMediaError {
    invalid_argument(
        ::service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::invalid_fragment_numbers_message(
            &[after],
        ),
    )
}

/// `ResourceNotFoundException` (HTTP 404). The modelled shape documents exactly one
/// condition — "The stream with the given name does not exist" — so it is answered for
/// an unresolvable stream identifier and for nothing else.
fn resource_not_found(message: impl Into<String>) -> GetMediaError {
    GetMediaErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(message.into()),
    })
    .into()
}

/// `InvalidEndpointException` (HTTP 400) — the modelled refusal of a read that used the
/// wrong endpoint: it resolved its stream, but at an address announced for another one.
/// The sentence is the class's own, stated once for both of this endpoint's data routes
/// ([`crate::service::wrong_endpoint`]).
fn invalid_endpoint() -> GetMediaError {
    GetMediaErrorModeled::InvalidEndpointException(InvalidEndpointException {
        message: Some(crate::service::wrong_endpoint::MESSAGE.to_string()),
    })
    .into()
}

/// The sentence a read past the stream's published CALL rate is refused with: the class's
/// own, which carries the remedy a throttled client follows.
///
/// Fixed text end to end. The rate is PUBLISHED for the operation rather than stated per
/// call, so the sentence carries no name, identifier or value from the request and nothing
/// from this store: what a throttled caller has to know is that the request was throttled
/// and that the call can be made later.
pub const CLIENT_CALL_LIMIT_MESSAGE: &str =
    "Kinesis Video Streams has throttled the request because you have exceeded the limit of \
     allowed client calls. Try making the call later.";

/// The sentence a read that arrived while the stream was already answering as many sessions
/// as it serves at once is refused with: the other class's own, fixed text for the same
/// reason.
pub const CLIENT_CONNECTION_LIMIT_MESSAGE: &str =
    "Kinesis Video Streams has throttled the request because you have exceeded the limit of \
     allowed client connections.";

/// `ClientLimitExceededException` (HTTP 400) — the modelled refusal of a read past the
/// capacity the stream's published call rate refills ([`crate::state::read_rate`]).
fn client_limit_exceeded() -> GetMediaError {
    GetMediaErrorModeled::ClientLimitExceededException(ClientLimitExceededException {
        message: Some(CLIENT_CALL_LIMIT_MESSAGE.to_string()),
    })
    .into()
}

/// `ConnectionLimitExceededException` (HTTP 400) — the modelled refusal of a read that
/// arrived while the stream was already answering as many `GetMedia` sessions as it serves
/// at once ([`crate::state::read_rate`]).
fn connection_limit_exceeded() -> GetMediaError {
    GetMediaErrorModeled::ConnectionLimitExceededException(ConnectionLimitExceededException {
        message: Some(CLIENT_CONNECTION_LIMIT_MESSAGE.to_string()),
    })
    .into()
}

/// The connection one admitted `GetMedia` holds on its stream while the session is being
/// served, given back once it has been answered.
///
/// A `GetMedia` call holds its connection for the session it serves, so what the stream is
/// serving together is what this endpoint has not answered yet — and a count left raised by a
/// path that returned early would have the stream refuse connections for ever. So the
/// connection is given back by a GUARD, which every path out of the handler releases: the one
/// that stops a session with an error in its payload, the one that serves it, and an
/// unwinding one.
///
/// Constructed holding NO connection and armed by the read the stream admitted
/// ([`Self::opened`]), because the stream a call addresses is only known once it has been
/// resolved. It takes this service's store on release, so the handler constructs it BEFORE it
/// locks that store: locals are dropped in reverse order, so the session's lock is released
/// before this guard takes it.
struct OpenReadSession {
    /// This service's store, where the stream's rate is held.
    state: ::engine::ServiceState<
        crate::state::ComAmazonawsKinesisvideomediaAwsacuityinletserviceState,
    >,
    /// The `StreamARN` of the stream whose connection is held, once a read has been admitted
    /// on it; `None` for a call that was never admitted, which holds nothing to give back.
    stream_arn: Option<String>,
}

impl OpenReadSession {
    /// A guard holding no connection yet: what a call that has not been metered holds.
    fn none(
        state: ::engine::ServiceState<
            crate::state::ComAmazonawsKinesisvideomediaAwsacuityinletserviceState,
        >,
    ) -> Self {
        Self {
            state,
            stream_arn: None,
        }
    }

    /// Record that the stream `stream_arn` names admitted this read, so the connection it
    /// took is given back when the session ends.
    fn opened(&mut self, stream_arn: &str) {
        self.stream_arn = Some(stream_arn.to_string());
    }
}

impl Drop for OpenReadSession {
    fn drop(&mut self) {
        if let Some(stream_arn) = self.stream_arn.take() {
            self.state.lock().finished_read(&stream_arn);
        }
    }
}

// ---------------------------------------------------------------------------
// The companion member a `StartSelector` type requires, and how its absence is
// stated.
// ---------------------------------------------------------------------------
//
// `StartSelector$StartSelectorType` is the only `@required` member of the shape:
// `AfterFragmentNumber`, `StartTimestamp` and `ContinuationToken` are all optional
// (`smithy_query(query="shape", shape="StartSelector")`), so WHICH of the three a
// selector type needs is this handler's rule rather than the schema's. The model
// declares one error class for every one of them — `InvalidArgumentException`, "The
// value for this input parameter is invalid" — so the MESSAGE is the only thing that
// says which member was missing, and Kinesis Video Streams words it the same way for
// all three: the requirement that was not met, then the whole selector as the request
// carried it.

/// One class of "the selector named a type whose companion member is absent" refusal:
/// the requirement the sentence leads with, and how that sentence spells the member the
/// selector arrived in.
///
/// Both are FIXED text per class — the fragment-number class names the selector TYPE
/// that needed a companion, the other two name the absent MEMBER, and the two spellings
/// of `StartSelector` are the service's own — so they are stated here, once, beside the
/// one renderer of the selector itself.
#[derive(Clone, Copy, Debug)]
struct MissingCompanion {
    /// What the sentence says must be specified.
    requirement: &'static str,
    /// How the sentence spells the `StartSelector` member it then renders.
    selector: &'static str,
}

/// `FRAGMENT_NUMBER` with no `AfterFragmentNumber` — "Start with the chunk after a
/// specific fragment" names no fragment.
const FRAGMENT_NUMBER_WITHOUT_FRAGMENT: MissingCompanion = MissingCompanion {
    requirement: "FRAGMENT_NUMBER",
    selector: "startSelector",
};

/// `PRODUCER_TIMESTAMP` or `SERVER_TIMESTAMP` with no `StartTimestamp` — a timestamp
/// selector names no timestamp. One class for both types: the sentence states the absent
/// member, and the selector rendering beside it carries which of the two was asked for.
const TIMESTAMP_WITHOUT_START: MissingCompanion = MissingCompanion {
    requirement: "Start Timestamp",
    selector: "StartSelector",
};

/// `CONTINUATION_TOKEN` with no `ContinuationToken` — a resumption names no cursor.
const CONTINUATION_TOKEN_WITHOUT_TOKEN: MissingCompanion = MissingCompanion {
    requirement: "ContinuationToken",
    selector: "StartSelector",
};

/// The refusal for a selector missing the companion member its type requires:
/// `InvalidArgumentException` (HTTP 400) stating the requirement and then the selector
/// the request carried.
fn missing_companion(class: MissingCompanion, selector: &StartSelector) -> GetMediaError {
    invalid_argument(format!(
        "{} must be specified for {} : {}",
        class.requirement,
        class.selector,
        rendered_start_selector(selector)
    ))
}

/// The `StartSelector` a request carried, rendered as a modelled structure renders: the
/// shape's name over its four members, in the order the model declares them, each either
/// the value the request stated for it or the one spelling of a member the request left
/// unset.
///
/// Both the form and that spelling are the shared ones every clause of this emulator
/// quotes a structure through (`service_common::validation::rendered_record` over
/// `service_common::validation::UNSET_MEMBER`), so the sentence above and a boundary
/// clause about the same selector cannot render one value two ways. The member names are
/// the API's own lower-camel spellings, which is how this family's messages name them.
fn rendered_start_selector(selector: &StartSelector) -> String {
    let timestamp = selector.start_timestamp.as_ref().map(stated_instant);
    ::service_common::validation::rendered_record(
        "StartSelector",
        &[
            ("startSelectorType", selector.start_selector_type.as_str()),
            (
                "afterFragmentNumber",
                stated_or_unset(selector.after_fragment_number.as_deref()),
            ),
            (
                "startTimestamp",
                timestamp
                    .as_deref()
                    .unwrap_or(::service_common::validation::UNSET_MEMBER),
            ),
            (
                "continuationToken",
                stated_or_unset(selector.continuation_token.as_deref()),
            ),
        ],
    )
}

/// A string member as the rendering above states it: the value the request carried, or the
/// unset spelling when it carried none.
fn stated_or_unset(value: Option<&str>) -> &str {
    value.unwrap_or(::service_common::validation::UNSET_MEMBER)
}

/// An instant as the rendering above states it: the RFC 3339 date-time form, which is both
/// what Smithy's `date-time` is and what an SDK prints a timestamp member as.
///
/// An instant the date-time formatter cannot express keeps the epoch-second number the
/// request carried, rather than being stated as a member that was never sent.
fn stated_instant(value: &::aws_smithy_types::DateTime) -> String {
    value
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|_| value.secs().to_string())
}

/// Half a millisecond, in nanoseconds: what [`wire_timestamp_millis`] adds before it
/// divides, which is what makes that division round to the nearest millisecond.
const HALF_MILLISECOND_NANOS: i64 = 500_000;

/// A timestamp a request carried, in epoch milliseconds at the NEAREST millisecond, or
/// `None` for one the platform's millisecond space cannot hold.
///
/// Millisecond is the resolution this archive stamps a fragment at, and the resolution a
/// caller's timestamp has to be read at to name one: these protocols carry a timestamp as
/// epoch SECONDS with a fractional part, and a decimal fraction of a second is not a
/// binary fraction (`…9.484` arrives as `…9.48399996…`), so taking the sub-second nanos as
/// they stand and dividing them down would place a cursor one millisecond BEFORE the
/// instant the caller named. The sibling read plane reads the same wire form at the same
/// resolution
/// ([`::service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::date_time_millis`]),
/// so one archive is queried in one integer space.
///
/// A sub-second part that rounds up to a full second carries into the seconds, because
/// `secs * 1000 + 1000` is the next second in that same space.
fn wire_timestamp_millis(value: &::aws_smithy_types::DateTime) -> Option<i64> {
    value.secs().checked_mul(1000).and_then(|millis| {
        millis.checked_add((i64::from(value.subsec_nanos()) + HALF_MILLISECOND_NANOS) / 1_000_000)
    })
}

/// One fragment's SERVER stamp — the instant this service received it — in epoch
/// milliseconds. The stamp every selector that reads receive order resolves its cursor
/// from, and the one every emitted chunk's `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW` is
/// measured in.
fn server_millis_of(fragment: &crate::state::Fragment) -> i64 {
    crate::state::epoch_millis(fragment.server_timestamp)
}

/// One fragment's PRODUCER stamp — the instant the producer says it was captured — in
/// epoch milliseconds. The order [`crate::state::MediaStream::fragments`] is held in.
fn producer_millis_of(fragment: &crate::state::Fragment) -> i64 {
    crate::state::epoch_millis(fragment.producer_timestamp)
}

/// The greatest stamp any held fragment carries of the one `stamp` reads, or `0` for a log
/// that holds nothing.
fn newest_stamp(
    fragments: &[crate::state::Fragment],
    stamp: impl Fn(&crate::state::Fragment) -> i64,
) -> i64 {
    fragments.iter().map(stamp).max().unwrap_or_default()
}

/// Where a session starts, given which of the log's fragments the read has to DELIVER:
/// the LOWEST index of those fragments, and the end of the log when it has none to
/// deliver.
///
/// The one rule every cursor this handler resolves from a fragment's own properties
/// follows. A session is a CONTIGUOUS run of the log to its end, and the log is held in one
/// order only — by the instant the producer captured each fragment at
/// ([`crate::state::MediaStream::fragments`]) — so for any OTHER property of a fragment
/// index order and that property's order need not agree: the first fragment the read has to
/// deliver can sit behind another it also has to deliver, and starting at the one named
/// instead would leave that other fragment undelivered by every read of that kind. Taking
/// the lowest index leaves none of them behind, at the cost of also re-delivering the
/// chunks that sit between them in the log — which is the safe side, since a repeated chunk
/// is media the client already has while a skipped one is media no read would ever hand it
/// (the same reading the continuation tokens a session hands out follow). Where the log IS
/// ordered by the property being read, that index is the only one that qualifies anyway.
fn cursor_delivering(
    fragments: &[crate::state::Fragment],
    delivers: impl Fn(&crate::state::Fragment) -> bool,
) -> usize {
    fragments
        .iter()
        .position(delivers)
        .unwrap_or(fragments.len())
}

/// Where a session starts when the chunk it has to start with is named by one of a
/// fragment's two timestamps: the cursor of the fragments stamped at or after the instant
/// `wanted` resolves to ([`cursor_delivering`]).
///
/// The chunks that CONTAIN the instant `wanted` are the ones carrying the newest stamp that
/// is not after it, and the session delivers them and everything stamped later, so a run of
/// fragments sharing one instant is delivered whole rather than reduced to its newest
/// member. An instant older than every fragment carries no such stamp, so every fragment
/// held is one the read has to deliver and the cursor lands on the earliest chunk.
fn cursor_from_stamp(
    fragments: &[crate::state::Fragment],
    stamp: impl Fn(&crate::state::Fragment) -> i64,
    wanted: i64,
) -> usize {
    let covering = fragments
        .iter()
        .filter_map(|fragment| {
            let at = stamp(fragment);
            (at <= wanted).then_some(at)
        })
        .max();
    cursor_delivering(fragments, |fragment| match covering {
        Some(covering) => stamp(fragment) >= covering,
        None => true,
    })
}

/// Where a session starts when the chunk it has to start with is named by the fragment it
/// starts AFTER: the cursor of the fragments this stream numbered after `after`
/// ([`cursor_delivering`]).
///
/// "FRAGMENT_NUMBER - Start with the chunk after a specific fragment" makes the caller's
/// value a resumption cursor over the stream's NUMBERING, so the chunks the read has to
/// deliver are the ones whose number the stream minted after that one
/// ([`fragment_number_order`] states that numbering's order). Numbers are minted in the
/// order fragments are RECEIVED while the log is held in capture order
/// ([`crate::state::MediaStream::fragments`]), so a fragment numbered later can sit at a
/// lower index, which is why this is resolved like any other cursor over a property the
/// index order need not run with rather than as the named fragment's own index plus one.
fn cursor_after_fragment_number(fragments: &[crate::state::Fragment], after: &str) -> usize {
    cursor_delivering(fragments, |fragment| {
        fragment_number_order(&fragment.fragment_number, after) == ::std::cmp::Ordering::Greater
    })
}

/// The order the chunks of one session are WRITTEN into the payload: the offsets into
/// `run`, the contiguous slice of the log the session delivers, ordered by the fragment
/// number each of those chunks carries.
///
/// The returned stream's order is the operation's own: "Kinesis Video Streams then returns
/// a stream of chunks in order by fragment number." WHICH chunks a session delivers is a
/// contiguous run of the log the cursor names, and the log is held in one order only — by
/// the instant the producer captured each fragment at
/// ([`crate::state::MediaStream::fragments`]) — so the run's index order is not the
/// numbering's wherever a producer session names instants an earlier one already covered.
/// The payload is therefore written in this order and not in the order the run sits in the
/// log, so a client stitching chunks by the documented ordering reads them as the
/// documentation states.
///
/// A stable sort, so two chunks whose numbers compare equal — which the stream's own
/// numbering never mints, since a number names one chunk of a stream for its whole
/// lifetime — keep the order the log holds them in rather than an arbitrary one.
fn delivery_order(run: &[crate::state::Fragment]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..run.len()).collect();
    order.sort_by(|left, right| {
        fragment_number_order(
            &run[*left].fragment_number,
            &run[*right].fragment_number,
        )
    });
    order
}

/// Order two fragment numbers as the stream's numbering orders them: by the VALUE of the
/// decimal number each spells.
///
/// A fragment number is a decimal string of up to 128 digits (the modelled
/// `FragmentNumberString`, `^[0-9]+$`), which is wider than any integer type this platform
/// has, so the spellings are compared by how many significant digits each carries and then
/// byte by byte — which for decimal text is numeric order. Any other text is compared as
/// it stands, so the result is a total order over whatever a log holds rather than a
/// panic.
///
/// The stream's ARCHIVE read plane orders the same numbers the same way, for the same
/// reason, where it holds its own fragments in ingestion order
/// (`service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader`'s `numeric_order`):
/// one stream's numbering is one order, so if either of the two is ever changed the other
/// has to change with it.
fn fragment_number_order(left: &str, right: &str) -> std::cmp::Ordering {
    fn digits(number: &str) -> Option<&str> {
        (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| number.trim_start_matches('0'))
    }
    match (digits(left), digits(right)) {
        (Some(left), Some(right)) => left
            .len()
            .cmp(&right.len())
            .then_with(|| left.cmp(right)),
        _ => left.cmp(right),
    }
}

// ---------------------------------------------------------------------------
// Chunk framing: the Matroska `Tags` element Kinesis Video Streams adds to each
// chunk it returns.
// ---------------------------------------------------------------------------
//
// `GetMediaOutput$Payload` is documented as "a sequence of chunks from the specified
// stream" whose chunks "also include the following additional Matroska (MKV) tags:
// AWS_KINESISVIDEO_CONTINUATION_TOKEN, AWS_KINESISVIDEO_MILLIS_BEHIND_NOW,
// AWS_KINESISVIDEO_FRAGMENT_NUMBER, AWS_KINESISVIDEO_SERVER_TIMESTAMP,
// AWS_KINESISVIDEO_PRODUCER_TIMESTAMP", and "if an error occurs" the further pair
// AWS_KINESISVIDEO_ERROR_CODE / AWS_KINESISVIDEO_ERROR_ID over an enumerated catalog of
// conditions. That is the only place the continuation token reaches the client, and the
// only channel the model gives an error that stops a session that has already been
// answered, so the framing is part of this operation's contract.
//
// The producer's media bytes are passed through untouched — this operation neither
// parses nor re-muxes them — and the only thing written here is one `Tags` master
// element per emitted chunk (and one more for a session an error stopped), built from
// fixed Matroska elements whose ids the Matroska specification defines and whose sizes
// are EBML variable-size integers (RFC 8794 section 4). A Matroska reader/muxer crate
// would be the right tool for parsing or rewriting media; emitting these fixed metadata
// blocks is the whole of the format work here, so it is written against the spec
// directly. This module therefore carries a WRITER only: no code path in this crate
// parses EBML.

/// Matroska `Tags` (level-1 master element). Element ids are written verbatim: an id
/// is itself already an EBML variable-size integer.
pub const ID_TAGS: &[u8] = &[0x12, 0x54, 0xC3, 0x67];
/// Matroska `Tag` (a group of `SimpleTag`s inside `Tags`).
pub const ID_TAG: &[u8] = &[0x73, 0x73];
/// Matroska `SimpleTag` (one name/value pair).
pub const ID_SIMPLE_TAG: &[u8] = &[0x67, 0xC8];
/// Matroska `TagName` (the pair's name, UTF-8).
pub const ID_TAG_NAME: &[u8] = &[0x45, 0xA3];
/// Matroska `TagString` (the pair's value, UTF-8).
pub const ID_TAG_STRING: &[u8] = &[0x44, 0x87];

/// How much media one `GetMedia` session carries before it ends and hands back the
/// continuation token that resumes there.
///
/// A real session streams continuously, at a rate this operation's documentation
/// states as "up to 25 megabytes per second"; this emulator answers one buffered
/// response, so it bounds a session at one second of that documented (decimal) rate
/// rather than at the size of the whole stream. A session always carries at least one
/// chunk, so a stream of larger fragments still makes progress.
const MAX_SESSION_BYTES: usize = 25_000_000;

/// Room allowed per chunk for its `Tags` element: five `SimpleTag`s of a tag name and
/// a short decimal value. Counted against [`MAX_SESSION_BYTES`] alongside the media
/// bytes, so a run of tiny chunks cannot carry an unbounded amount of framing past the
/// session bound, and reused as the response buffer's allocation hint. The element
/// itself is always written in full, whatever its size.
const TAGS_ELEMENT_BUDGET: usize = 256;

/// Append the EBML variable-size integer (RFC 8794 section 4.4) encoding `size`,
/// in the shortest width that can hold it.
fn push_ebml_size(out: &mut Vec<u8>, size: u64) {
    for width in 1..=8usize {
        let bits = 7 * width;
        // VINT_DATA of all ones is reserved for "unknown size", so the largest
        // representable length at this width is two less than the power of two.
        let max = (1u64 << bits) - 2;
        if size <= max {
            // The marker bit sits immediately above the VINT_DATA bits, which puts
            // the whole value in exactly `width` big-endian bytes.
            let encoded = (size | (1u64 << bits)).to_be_bytes();
            out.extend_from_slice(&encoded[8 - width..]);
            return;
        }
    }
    // Unreachable: `size` is a slice length, and no slice here approaches 2^56 - 2
    // bytes. Fail loudly in a test build rather than emit a differently-shaped
    // element; 0xFF, the "unknown size" VINT, is the honest encoding of a length this
    // writer cannot state.
    debug_assert!(false, "element body of {size} bytes exceeds the largest EBML size");
    out.push(0xFF);
}

/// Append one EBML element: its id, its size, then `body`.
///
/// This writer is the whole of this crate's EBML surface: the chunk framing a
/// `GetMedia` payload carries. There is no reader here — this operation never parses
/// media or metadata, it only emits it (`tests/all/get_media.rs` carries the inverse
/// reader that checks what this writes).
pub fn push_ebml_element(out: &mut Vec<u8>, id: &[u8], body: &[u8]) {
    out.extend_from_slice(id);
    push_ebml_size(out, body.len() as u64);
    out.extend_from_slice(body);
}

/// The `Tags` element Kinesis Video Streams appends to one returned chunk, carrying
/// the five `AWS_KINESISVIDEO_*` values `GetMediaOutput$Payload` documents for a chunk.
/// Both timestamps are epoch milliseconds, the unit the service reports them in.
fn kvs_tags_element(
    fragment_number: &str,
    server_timestamp_millis: i64,
    producer_timestamp_millis: i64,
    continuation_token: &str,
    millis_behind_now: i64,
) -> Vec<u8> {
    tags_element(&[
        (
            "AWS_KINESISVIDEO_FRAGMENT_NUMBER",
            fragment_number.to_string(),
        ),
        (
            "AWS_KINESISVIDEO_SERVER_TIMESTAMP",
            server_timestamp_millis.to_string(),
        ),
        (
            "AWS_KINESISVIDEO_PRODUCER_TIMESTAMP",
            producer_timestamp_millis.to_string(),
        ),
        (
            "AWS_KINESISVIDEO_CONTINUATION_TOKEN",
            continuation_token.to_string(),
        ),
        (
            "AWS_KINESISVIDEO_MILLIS_BEHIND_NOW",
            millis_behind_now.to_string(),
        ),
    ])
}

/// The `Tags` element that ends a session an error stopped, carrying the other pair
/// `GetMediaOutput$Payload` documents — "The following tags will be present if an error
/// occurs: AWS_KINESISVIDEO_ERROR_CODE … AWS_KINESISVIDEO_ERROR_ID" — for the condition
/// that stopped it.
fn kvs_error_tags_element(stop: SessionStop) -> Vec<u8> {
    tags_element(&[
        ("AWS_KINESISVIDEO_ERROR_CODE", stop.code.to_string()),
        ("AWS_KINESISVIDEO_ERROR_ID", stop.id.to_string()),
    ])
}

/// One Matroska `Tags` element over `pairs`: a single `Tag` holding one `SimpleTag` per
/// name/value pair, in the order given. The one writer of this framing, so a chunk's
/// metadata and a stopped session's error are written the same shape.
fn tags_element(pairs: &[(&str, String)]) -> Vec<u8> {
    let mut tag_body = Vec::new();
    for (name, value) in pairs {
        let mut simple_tag = Vec::new();
        push_ebml_element(&mut simple_tag, ID_TAG_NAME, name.as_bytes());
        push_ebml_element(&mut simple_tag, ID_TAG_STRING, value.as_bytes());
        push_ebml_element(&mut tag_body, ID_SIMPLE_TAG, &simple_tag);
    }
    let mut tags_body = Vec::new();
    push_ebml_element(&mut tags_body, ID_TAG, &tag_body);
    let mut element = Vec::new();
    push_ebml_element(&mut element, ID_TAGS, &tags_body);
    element
}

// ---------------------------------------------------------------------------
// What stops a session, and how it is reported.
// ---------------------------------------------------------------------------
//
// A `GetMedia` response is answered 200 before its media is produced — the payload is a
// stream of chunks — so an error that stops the session cannot be reported as the HTTP
// status or as a modelled error shape. `GetMediaOutput$Payload` gives it its own channel:
// `AWS_KINESISVIDEO_ERROR_CODE`, "String description of an error that caused GetMedia to
// stop", and `AWS_KINESISVIDEO_ERROR_ID`, "Integer code of the error", over the catalog
// that documents them.
//
// The modelled errors stay what they are for: a request that names no single stream, no
// usable selector, a stream the registry does not hold or an identifier this handler
// cannot place on the stream never starts a session at all, and is answered with the
// modelled refusal for it.

/// One condition of the `GetMediaOutput$Payload` error catalog: the description the
/// payload reports as `AWS_KINESISVIDEO_ERROR_CODE` and the integer the catalog assigns
/// it, which it reports as `AWS_KINESISVIDEO_ERROR_ID`.
#[derive(Clone, Copy, Debug)]
struct SessionStop {
    /// "String description of an error that caused GetMedia to stop."
    code: &'static str,
    /// "Integer code of the error."
    id: u64,
}

/// "4000 - Requested fragment is not found": the session was asked to start at a fragment
/// of this stream that its media log no longer holds. The description and the id are the
/// catalog's own
/// (`smithy_query(query="doc", shape="GetMediaOutput", member="Payload")`).
const REQUESTED_FRAGMENT_NOT_FOUND: SessionStop = SessionStop {
    code: "Requested fragment is not found",
    id: 4000,
};

/// Where a resolved request's session starts, or why it stopped before a chunk.
#[derive(Clone, Copy, Debug)]
enum SessionStart {
    /// The index in the stream's log of the first chunk the session delivers.
    At(usize),
    /// The session started, and stopped on this condition with no chunk delivered.
    Stopped(SessionStop),
}

/// What one resolved request answers with: the stream it addressed, and either the run of
/// chunks its session delivers or the error that stopped that session.
struct ResolvedSession {
    /// The addressed stream's registered `StreamName`.
    stream_name: String,
    /// The addressed stream's `StreamARN`, which its media log is held under.
    stream_arn: String,
    /// The log's id, which its continuation tokens are minted from.
    stream_id: u64,
    /// The content type the stream's media is reported with.
    content_type: String,
    /// The greatest server timestamp any fragment on the stream carries, in epoch
    /// milliseconds — the instant the chunk received most recently reached the service:
    /// what every emitted chunk's `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW` is measured from.
    newest_server_millis: i64,
    /// Where the session starts, or what stopped it.
    start: SessionStart,
    /// How many chunks this session carries, and how many media bytes they hold.
    chunks: usize,
    /// The media bytes of those chunks, for the response buffer's allocation.
    bytes: usize,
    /// The order those chunks are written into the payload: offsets into the run the
    /// session delivers, in fragment-number order ([`delivery_order`]).
    order: Vec<usize>,
}

/// The `GetMedia` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct GetMedia<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetMedia<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetMedia<Eng>
{
    type Input = GetMediaInput;
    type Output = GetMediaOutput;
    type Error = GetMediaError;

    const NAME: &'static str = "GetMedia";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_MEDIA_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_MEDIA_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            // Unreachable in this emulator: the router builds one `InMemoryEngine` and
            // hands it to every service. This operation IS implemented, so the condition
            // is not "nobody has written it": it is this emulator assembled without the
            // store the operation reads, which is a fault on the SERVER side and nothing
            // the caller can fix by changing its request. Answered as the internal failure
            // it is, in the one sentence this crate states for a missing media store —
            // the same answer the ingest route beside it gives the same condition
            // (`crate::service::put_media`).
            return Err(crate::scaffolded::Scaffolded::internal_failure(
                crate::state::STORE_UNAVAILABLE_MESSAGE,
            ));
        };

        // The stream is identified by EXACTLY one of the two identifiers, by the crate's
        // one statement of that rule (`crate::service::addressing`) — the same rule the
        // ingest route beside this one names its stream by: "If you
        // don't specify the streamName, you must specify the streamARN", and the two
        // name one resource, so a request carrying both says nothing about which to
        // believe.
        let name = input.stream_name.as_deref();
        let arn = input.stream_arn.as_deref();
        crate::service::addressing::exactly_one_stream_identifier(
            name,
            arn,
            STREAM_NAME_MEMBER,
            STREAM_ARN_MEMBER,
        )
        .map_err(invalid_argument)?;

        // IAM decides next, on this operation's own action and the stream the request
        // addresses: AWS evaluates authorization at the IAM layer ahead of the operation, so
        // a caller whose identity-based policies do not allow the call is refused with the
        // code and status AWS refuses an unauthorized call with — `AccessDeniedException`
        // (403), which this service's model declares no shape for (see `crate::scaffolded`)
        // — and nothing about the stream is resolved or served. Asked before this service's
        // store is locked, so only one store is ever held at a time.
        //
        // It follows the identifier check above only because the decision names the
        // resource the request addresses, and a request naming no single stream names none:
        // that check reads the request alone, exactly as the boundary validator that ran
        // before this handler does.
        let resource = crate::service::authorization::AddressedStream::of(
            &*self.engine,
            name,
            arn,
        );
        if let Some(refusal) = crate::service::authorization::authorization_refusal(
            &*self.engine,
            ctx,
            Self::NAME,
            &resource,
        ) {
            return Err(GetMediaError::access_denied(refusal));
        }

        // Each selector type carries its own companion member, per
        // `StartSelector$StartSelectorType`: FRAGMENT_NUMBER needs
        // `AfterFragmentNumber`, PRODUCER_TIMESTAMP / SERVER_TIMESTAMP need
        // `StartTimestamp`, CONTINUATION_TOKEN needs `ContinuationToken`, and NOW /
        // EARLIEST take nothing further.
        let selector = &input.start_selector;
        let selector_type = selector.start_selector_type.as_str();
        match selector_type {
            "FRAGMENT_NUMBER" if selector.after_fragment_number.is_none() => {
                return Err(missing_companion(
                    FRAGMENT_NUMBER_WITHOUT_FRAGMENT,
                    selector,
                ))
            }
            "PRODUCER_TIMESTAMP" | "SERVER_TIMESTAMP" if selector.start_timestamp.is_none() => {
                return Err(missing_companion(TIMESTAMP_WITHOUT_START, selector))
            }
            "CONTINUATION_TOKEN" if selector.continuation_token.is_none() => {
                return Err(missing_companion(
                    CONTINUATION_TOKEN_WITHOUT_TOKEN,
                    selector,
                ))
            }
            "EARLIEST" | "NOW" | "FRAGMENT_NUMBER" | "PRODUCER_TIMESTAMP" | "SERVER_TIMESTAMP"
            | "CONTINUATION_TOKEN" => {}
            other => {
                // Defensive: the framework's schema validation refuses a value outside
                // the modelled `StartSelectorType` enum with a 400 before `handle`
                // runs (pinned by the refusal table in `tests/all/get_media.rs`), so
                // this arm answers a type no request can actually carry.
                return Err(invalid_argument(format!(
                    "StartSelector.StartSelectorType must be one of [{}], got {other}.",
                    START_SELECTOR_TYPE_VALUES.join(", ")
                )))
            }
        }

        // The caller's `StartTimestamp` in epoch milliseconds — computed BEFORE any
        // state is locked, and refused when it does not fit. The member carries no
        // modelled range, so a client may send any JSON number, and unchecked
        // arithmetic on it would either panic on the request path (inside the state
        // guard, had it been taken) or silently wrap into a different cursor.
        let start_timestamp_millis = match selector.start_timestamp.as_ref() {
            Some(timestamp) => Some(wire_timestamp_millis(timestamp).ok_or_else(|| {
                invalid_argument("StartSelector.StartTimestamp is out of range.")
            })?),
            None => None,
        };

        // The connection an admitted read holds on its stream while the session is served.
        // Constructed BEFORE the store is locked, so the store's own guard is released first
        // and this one can take the store to give the connection back ([`OpenReadSession`]).
        let mut session = OpenReadSession::none(state.clone());

        let mut store = state.lock();

        // Resolve the stream, the cursor the selector names, and how much of the
        // stream this session carries.
        let ResolvedSession {
            stream_name,
            stream_arn,
            stream_id,
            content_type,
            newest_server_millis,
            start,
            chunks,
            bytes,
            order,
        } = {
            // The stream is the Kinesis Video Streams control plane's resource, so it
            // is resolved in that registry in the shared engine; this store holds only
            // the media produced to it, which is empty for a stream just created.
            let stream = store
                .resolve_stream(&*self.engine, name, arn)
                .ok_or_else(|| {
                    // The one sentence this family states for a stream that is not there
                    // to serve, held by the archive read plane and stated by the control
                    // plane too: fixed text carrying nothing from the request.
                    resource_not_found(
                        ::service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::STREAM_NOT_FOUND_MESSAGE
                            .to_string(),
                    )
                })?;
            // And the stream has to be the one the ADDRESS serves: an announced data
            // endpoint is the endpoint of the stream it was discovered for, so a read at
            // it naming another stream used the wrong endpoint — the one condition
            // `InvalidEndpointException` is declared for, and whose remedy is to discover
            // this stream's own endpoint and read there.
            if !crate::service::addressing::serves_the_addressed_stream(
                &*self.engine,
                &crate::service::addressing::RequestAddress::of_parts(ctx.parts()),
                &stream.arn,
            ) {
                return Err(invalid_endpoint());
            }
            let fragments = stream.fragments;
            // "The latest chunk on the stream" is the one the service received most
            // recently, so it is the GREATEST server stamp the log carries and not the
            // stamp of its last element: the log is held in capture order
            // ([`crate::state::MediaStream::fragments`]), so the fragment received last
            // can sit at any index. It is what NOW names and what every emitted chunk's
            // `AWS_KINESISVIDEO_MILLIS_BEHIND_NOW` is measured from, so one reading of
            // that sentence serves both.
            let newest_server_millis = newest_stamp(fragments, server_millis_of);
            let start = match selector_type {
                // "EARLIEST - Start with earliest available chunk on the stream."
                "EARLIEST" => SessionStart::At(0),
                // "NOW - Start with the latest chunk on the stream": the chunk the service
                // received most recently, which is the one carrying the greatest server
                // stamp the log holds — resolved like any other cursor named by a stamp,
                // so the session starts at the lowest index of the fragments that carry
                // it and the chunk it starts with reports no milliseconds behind now. An
                // empty log carries no chunk at all, and its cursor sits at its end.
                "NOW" => SessionStart::At(cursor_from_stamp(
                    fragments,
                    server_millis_of,
                    newest_server_millis,
                )),
                // "FRAGMENT_NUMBER - Start with the chunk AFTER a specific fragment."
                "FRAGMENT_NUMBER" => {
                    let after = selector.after_fragment_number.as_deref().unwrap_or_default();
                    if fragments
                        .iter()
                        .any(|fragment| fragment.fragment_number == after)
                    {
                        // The chunks to deliver are the ones this stream numbered after the
                        // one the caller named, wherever the log holds them
                        // ([`cursor_after_fragment_number`]).
                        SessionStart::At(cursor_after_fragment_number(fragments, after))
                    } else if stream.names_a_dropped_fragment(after) {
                        // A number this stream MINTED whose chunk its log no longer
                        // holds names a fragment of the stream that is not there to
                        // start after: the documented condition, reported in the
                        // payload of the session it stops rather than as a refusal of
                        // the caller's value, which is not invalid.
                        SessionStart::Stopped(REQUESTED_FRAGMENT_NOT_FOUND)
                    } else {
                        // A number no fragment of this stream was ever stored under
                        // names nothing on it, so no session starts. The stream
                        // exists, so this is an invalid argument and not the one
                        // condition `ResourceNotFoundException` documents ("The
                        // stream with the given name does not exist"). The sentence
                        // states the fragment number the REQUEST carried and nothing
                        // this store holds.
                        return Err(invalid_fragment_number(after));
                    }
                }
                // "PRODUCER_TIMESTAMP or SERVER_TIMESTAMP - Start with the chunk
                // CONTAINING a fragment with the specified timestamp": the cursor is the
                // one this crate resolves from a stamp, over whichever of the two stamps
                // the selector names ([`cursor_from_stamp`] states that rule).
                "PRODUCER_TIMESTAMP" | "SERVER_TIMESTAMP" => {
                    let wanted = start_timestamp_millis.unwrap_or_default();
                    let stamp: fn(&crate::state::Fragment) -> i64 =
                        if selector_type == "PRODUCER_TIMESTAMP" {
                            producer_millis_of
                        } else {
                            server_millis_of
                        };
                    SessionStart::At(cursor_from_stamp(fragments, stamp, wanted))
                }
                // "CONTINUATION_TOKEN - Read using the specified continuation token":
                // the cursor is whatever this service recorded when it minted the
                // token, and a token it never minted (or one minted for another
                // stream) names no chunk.
                "CONTINUATION_TOKEN" => {
                    let token = selector.continuation_token.as_deref().unwrap_or_default();
                    match store.continuation(token, &stream.arn) {
                        Some(index) => SessionStart::At(index),
                        // A cursor of THIS log whose fragment has since been dropped
                        // still names a fragment of the stream —
                        // one that is not there to resume at — which is the same
                        // documented condition the fragment-number arm above reports,
                        // and reported the same way.
                        None if store.cursor_names_a_dropped_fragment(token, &stream.arn) => {
                            SessionStart::Stopped(REQUESTED_FRAGMENT_NOT_FOUND)
                        }
                        // A token this service cannot place on the stream at all is a
                        // token it cannot decode, whatever text it carries.
                        None => return Err(invalid_argument(UNDECODABLE_CONTINUATION_TOKEN_MESSAGE)),
                    }
                }
                // Every modelled selector type is handled above, and an unmodelled one
                // was already refused.
                _ => SessionStart::At(0),
            };
            // A cursor at or past the end of the log names no chunk, which is an empty
            // payload rather than a failure. A session an error stopped delivers none.
            let start = match start {
                SessionStart::At(index) => SessionStart::At(index.min(fragments.len())),
                stopped @ SessionStart::Stopped(_) => stopped,
            };
            // How much of the log this session carries: one session's worth of media,
            // and always at least one chunk so a stream of oversized fragments still
            // makes progress.
            let mut chunks = 0usize;
            let mut bytes = 0usize;
            if let SessionStart::At(start) = start {
                for fragment in &fragments[start..] {
                    let grown = bytes.saturating_add(fragment.chunk.len());
                    // The framing this chunk will carry counts against the session too:
                    // measuring media bytes alone would let a long run of tiny chunks
                    // answer far more than one session's worth of payload.
                    let framed = grown.saturating_add(
                        chunks.saturating_add(1).saturating_mul(TAGS_ELEMENT_BUDGET),
                    );
                    if chunks > 0 && framed > MAX_SESSION_BYTES {
                        break;
                    }
                    bytes = grown;
                    chunks += 1;
                }
            }
            // The order those chunks are written into the payload: the documented order of
            // the returned stream, which the run's own index order is not whenever a
            // producer session named instants an earlier one already covered.
            let order = match start {
                SessionStart::At(start) => {
                    delivery_order(&fragments[start..start.saturating_add(chunks)])
                }
                SessionStart::Stopped(_) => Vec::new(),
            };
            ResolvedSession {
                stream_name: stream.name.clone(),
                stream_arn: stream.arn.clone(),
                stream_id: stream.id,
                content_type: stream.content_type.clone(),
                newest_server_millis,
                start,
                chunks,
                bytes,
                order,
            }
        };

        // The stream's own published read rate, metered now that the call has resolved the
        // one stream it addresses — the identity that rate is stated per — and before any
        // media is served or any cursor minted: "A client can call GetMedia up to five times
        // per second per stream" ([`crate::state::read_rate`] states that rule and both
        // readings of it). A read the stream does not serve spends no capacity and holds no
        // connection, and the connection an admitted one takes is given back by the guard
        // above when this session ends, however it ends.
        match store.arriving_read(&stream_arn, ::std::time::Instant::now()) {
            crate::state::ReadAdmission::Admitted => session.opened(&stream_arn),
            refused => {
                let refusal = match refused {
                    crate::state::ReadAdmission::PastTheConnectionLimit => {
                        connection_limit_exceeded()
                    }
                    _ => client_limit_exceeded(),
                };
                drop(store);
                tracing::debug!(
                    operation = Self::NAME,
                    stream = %stream_name,
                    stream_arn = %stream_arn,
                    start_selector_type = selector_type,
                    refused = ?refused,
                    request_uri = ?ctx.parts().uri,
                    "throttled a media read"
                );
                return Err(refusal);
            }
        }

        // A session an error stopped carries that error where the payload contract
        // states it, and no media: the response was already answered 200, so the
        // condition reaches the client as the `Tags` element the session ends with.
        let start = match start {
            SessionStart::At(index) => index,
            SessionStart::Stopped(stop) => {
                drop(store);
                tracing::debug!(
                    operation = Self::NAME,
                    stream = %stream_name,
                    stream_arn = %stream_arn,
                    start_selector_type = selector_type,
                    error_code = stop.code,
                    error_id = stop.id,
                    request_uri = ?ctx.parts().uri,
                    "stopped a media session"
                );
                return Ok(GetMediaOutput {
                    content_type: Some(content_type),
                    payload: kvs_error_tags_element(stop),
                });
            }
        };

        // One continuation token per emitted chunk, each resuming with the chunks of this
        // session the client has not been handed yet — which is what makes two sequential
        // calls deliver every chunk of the stream between them. A cursor names ONE position
        // in the log, and the chunks a session has left can sit either side of the ones it
        // already delivered once the two orders disagree, so the token a chunk carries names
        // the LOWEST log position still to deliver after it: everything the session had left
        // is then delivered by the read that resumes there, at the cost of repeating a chunk
        // that sits behind it in the log — which is the safe side of "get the next chunk
        // where the last request terminated", since a repeated chunk is media the client
        // already has while a skipped one is media no read would ever hand it. The token the
        // last chunk carries resumes past the whole run, where a session that delivered
        // everything stops. Where the delivered order IS the log's own — every read of a log
        // a single in-order producer wrote — that position is the one right after the chunk
        // itself, so such a session repeats nothing.
        //
        // The cursor is recorded on the stream's own log, which moves it with the fragments
        // every later write shifts, so it keeps naming that fragment however the log is
        // written to in between.
        //
        // Walked once from the end of the run, so each chunk's resume position is the
        // running lowest offset of the chunks behind it in the delivered order.
        let mut resume_positions = vec![chunks; order.len()];
        let mut lowest_left = chunks;
        for delivered in (0..order.len()).rev() {
            resume_positions[delivered] = lowest_left;
            lowest_left = lowest_left.min(order[delivered]);
        }
        let tokens: Vec<String> = resume_positions
            .iter()
            .map(|resume_at| {
                store.record_continuation(&stream_arn, stream_id, start.saturating_add(*resume_at))
            })
            .collect();

        // The payload: each stored chunk verbatim, followed by its own `Tags` element.
        // The media bytes are copied once, straight out of the store. The slice is
        // taken through `get`, so the cursor can only ever bound the run the block
        // above measured under this same lock — and a registered stream with no log
        // here carries no chunk at all, which is the empty payload.
        let mut payload =
            Vec::with_capacity(bytes.saturating_add(chunks.saturating_mul(TAGS_ELEMENT_BUDGET)));
        let emitted = store
            .streams
            .get(&stream_arn)
            .map_or(&[][..], |stream| stream.fragments.as_slice())
            .get(start..start.saturating_add(chunks));
        debug_assert!(
            emitted.is_some(),
            "the stream and its cursor were resolved from this same locked store"
        );
        if let Some(fragments) = emitted {
            for (offset, token) in order.iter().zip(&tokens) {
                let Some(fragment) = fragments.get(*offset) else {
                    debug_assert!(
                        false,
                        "the delivery order indexes the run it was computed from"
                    );
                    continue;
                };
                let server_millis = crate::state::epoch_millis(fragment.server_timestamp);
                payload.extend_from_slice(&fragment.chunk);
                payload.extend_from_slice(&kvs_tags_element(
                    &fragment.fragment_number,
                    server_millis,
                    crate::state::epoch_millis(fragment.producer_timestamp),
                    token,
                    // "how far behind the chunk returned in the response is from the
                    // latest chunk on the stream". Never negative: the stamp it is
                    // measured from is the greatest the log carries, so no chunk's own
                    // stamp is after it.
                    newest_server_millis.saturating_sub(server_millis),
                ));
            }
        }
        drop(store);

        tracing::debug!(
            operation = Self::NAME,
            stream = %stream_name,
            // The ARN the control-plane registry holds for this stream: the one identity
            // both planes address it by, whichever identifier the request carried.
            stream_arn = %stream_arn,
            start_selector_type = selector_type,
            cursor = start,
            chunks,
            payload_bytes = payload.len(),
            // Debug-formatted, not interpolated: the URI is raw request input, so it
            // reaches the log as a quoted, escaped value and cannot forge a log line.
            request_uri = ?ctx.parts().uri,
            "served a media session"
        );

        Ok(GetMediaOutput {
            content_type: Some(content_type),
            payload,
        })
    }
}
