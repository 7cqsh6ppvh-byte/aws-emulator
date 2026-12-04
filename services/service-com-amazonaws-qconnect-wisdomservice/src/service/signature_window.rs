// SPDX-License-Identifier: CC0-1.0

//! How long a signature over a request to this endpoint stays usable, and how a request
//! presented past that is refused.
//!
//! A SigV4 signature covers the instant it was made at, and AWS accepts a header-signed
//! request only while that instant is inside the signing window around its own clock — "the
//! date and time ... must be within 5 minutes of the request time" (AWS General Reference,
//! *Signature Version 4 signing process*, `Handling dates in Signature Version 4`). A
//! request presented after its window has passed is refused for the SIGNATURE's age, which
//! AWS states as such: HTTP 403, the error type [`EXPIRED_SIGNATURE_CODE`] — the code an SDK
//! keys its clock-skew correction and its retry decision on — and the sentence
//! [`expired_signature_message`] builds, which names the three instants a caller needs to
//! see the skew: the one the request itself signed, the start of the window that was
//! accepted, and this service's own clock.
//!
//! The emulator verifies every signature centrally and a service never checks one itself, so
//! this is not a second signature check: the SIGNATURE is the authentication layer's, and
//! what lives here is the WINDOW, which is this endpoint's own and narrower than the one
//! that layer enforces. It is read at the two seams a service is handed the request at:
//!
//! * [`SignatureExpired`] — an author-written operation the service names from
//!   `Service::override_operation`, which the router resolves BEFORE it runs anything, so a
//!   request whose window has passed is refused ahead of every handler, whichever operation
//!   it addressed;
//! * [`SignatureExpiryDefinition`] — the service's own definition, where `refusal_response`
//!   renders what the authentication layer refused. That layer reaches its own verdict about
//!   a request's instant and reports it with a code of its own, which a wording seam cannot
//!   see (`Service::override_refusal` is handed the structural refusal alone), so the verdict
//!   is restated from the request here.
//!
//! Nothing here reads a credential, a secret or any state, and nothing is written: the
//! request is read only for the instant it STATES it was signed at, and the answer is built
//! from that instant and this service's clock.
//!
//! A query-signed (presigned) URL is NOT judged here. Such a URL carries its own validity
//! window (`X-Amz-Expires`), which is what decides how long it stays usable — the upload,
//! asset and attachment URLs this service hands out are signed that way — so a URL signed an
//! hour ago and valid for a day is not an expired signature.

use super::*;
use ::std::time::{Duration, SystemTime};

/// How long after the instant it signed a header-signed request stays usable: five minutes
/// (AWS General Reference, *Signature Version 4 signing process*).
const SIGNING_WINDOW: Duration = Duration::from_secs(5 * 60);

/// The error type AWS answers a request whose signature's window has passed: the signature
/// is intact and the caller resolved, and what refused the request is the AGE of what it
/// signed.
const EXPIRED_SIGNATURE_CODE: &str = "InvalidSignatureException";

/// The code the emulator's authentication layer reports for its OWN verdict about a
/// request's instant, which this endpoint restates ([`SignatureExpiryDefinition`]): the
/// layer's window is wider than this endpoint's, so a request it refuses is one this
/// endpoint refuses too — for the signature's age, in the words below.
const REPORTED_REQUEST_TIME_SKEW: &str = "RequestTimeTooSkewed";

/// The header a header-signed request states its signing instant in.
const X_AMZ_DATE: &str = "x-amz-date";

/// The query parameter a PRESIGNED URL states its own validity window in. A request
/// carrying one is judged by that window and not by this one (see the module docs).
const X_AMZ_EXPIRES: &str = "X-Amz-Expires";

/// The sentence AWS refuses a request whose signing window has passed with.
///
/// Its fixed text names the window it was refused on, and its three variable parts are the
/// instant the request itself signed, the start of the window that was accepted (exactly
/// [`SIGNING_WINDOW`] before this service's clock) and this service's clock, each in the
/// stamp form SigV4 signs an instant in. Every one of them comes from the request as
/// received or from this service's own clock.
fn expired_signature_message(signed_at: SystemTime, now: SystemTime) -> String {
    let window_opened = now
        .checked_sub(SIGNING_WINDOW)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    format!(
        "Signature expired: {} is now earlier than {} ({} - {} min.)",
        amz_stamp(signed_at),
        amz_stamp(window_opened),
        amz_stamp(now),
        SIGNING_WINDOW.as_secs() / 60,
    )
}

/// `instant` in the SigV4 stamp form `YYYYMMDDTHHMMSSZ`: the form a request signs its own
/// instant in, so the refusal states every instant it names the one way.
///
/// Rendered through the timestamp library's own RFC 3339 writer, with the separators that
/// form omits removed, rather than by any calendar arithmetic written here. Rendered to the
/// SECOND: the stamp spells no fraction, and a clock reading carries one, so the sub-second
/// part is dropped before the calendar renders it. An instant no calendar can render states
/// nothing rather than text nothing computed.
fn amz_stamp(instant: SystemTime) -> String {
    let instant = ::aws_smithy_types::DateTime::from(instant);
    ::aws_smithy_types::DateTime::from_secs(instant.secs())
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default()
        .replace(['-', ':'], "")
}

/// The instant `instant` — a SigV4 stamp `YYYYMMDDTHHMMSSZ` — names, or `None` for anything
/// that is not that form.
///
/// Parsed by the timestamp library's own RFC 3339 reader: SigV4's basic form differs from
/// RFC 3339 only in the separators it omits, so they are put back and the library reads it.
fn amz_instant(stamp: &str) -> Option<SystemTime> {
    let (date, time) = stamp.strip_suffix('Z')?.split_once('T')?;
    if date.len() != 8 || time.len() != 6 {
        return None;
    }
    if !date.chars().chain(time.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let rfc3339 = format!(
        "{}-{}-{}T{}:{}:{}Z",
        &date[..4],
        &date[4..6],
        &date[6..],
        &time[..2],
        &time[2..4],
        &time[4..]
    );
    let parsed = ::aws_smithy_types::DateTime::from_str(
        &rfc3339,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .ok()?;
    SystemTime::try_from(parsed).ok()
}

/// The instant a HEADER-SIGNED request states it was signed at, or `None` for every other
/// request: one presenting no `Authorization` header (nothing signed an instant), one
/// stating no readable stamp, and a presigned URL, which carries its own validity window.
fn signed_at(req: &RtRequest) -> Option<SystemTime> {
    req.headers().get(::http::header::AUTHORIZATION.as_str())?;
    if request_query(req.uri())
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .any(|(parameter, _)| parameter.eq_ignore_ascii_case(X_AMZ_EXPIRES))
    {
        return None;
    }
    amz_instant(req.headers().get(X_AMZ_DATE)?)
}

/// The query of a request URI, empty for one carrying none.
fn request_query(uri: &str) -> &str {
    uri.split_once('?').map(|(_, query)| query).unwrap_or("")
}

/// `instant` with its sub-second part dropped.
///
/// A request states its signing instant to the SECOND — that is all the stamp form carries
/// — so the window is judged at that granularity: a request signed exactly at the window's
/// edge is not refused by a fraction of a second its own stamp cannot state, and the
/// instants the refusal names are exactly the ones it was judged against.
fn to_the_second(instant: SystemTime) -> SystemTime {
    match instant.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => SystemTime::UNIX_EPOCH + Duration::from_secs(since.as_secs()),
        Err(_) => instant,
    }
}

/// How this endpoint refuses `req` for the age of what it signed, at `now`, or `None` for a
/// request inside the window and for one that states no signing instant to judge.
fn expired(req: &RtRequest, now: SystemTime) -> Option<Refused> {
    let now = to_the_second(now);
    let signed_at = signed_at(req)?;
    let elapsed = now.duration_since(signed_at).ok()?;
    (elapsed > SIGNING_WINDOW).then(|| Refused {
        code: EXPIRED_SIGNATURE_CODE.to_string(),
        message: expired_signature_message(signed_at, now),
    })
}

/// Whether the PRESIGNED URL `req` presents states its own validity window and that window
/// has already passed at `now`.
///
/// A query-signed URL carries the instant it was signed at and how long it stays usable
/// (`X-Amz-Date`, `X-Amz-Expires`), and the authentication layer judges it by them — reaching
/// one verdict for a URL presented too late and the same verdict for one presenting no usable
/// credential at all, so WHICH of the two a refusal is about can only be read back off the
/// URL. That is what this answers, for the data planes to word the two classes apart
/// ([`super::data_plane`]); the window itself is not re-judged here, and a request stating no
/// readable stamp or no window is not one this reports as late.
///
/// `false` for a header-signed request: one carries no window of its own, and its signing
/// window is [`SignatureExpired`]'s subject instead.
pub(super) fn presigned_window_passed(req: &RtRequest, now: SystemTime) -> bool {
    let mut signed_at: Option<SystemTime> = None;
    let mut window: Option<Duration> = None;
    for (parameter, value) in request_query(req.uri())
        .split('&')
        .filter_map(|pair| pair.split_once('='))
    {
        if parameter.eq_ignore_ascii_case(X_AMZ_DATE_PARAMETER) {
            signed_at = amz_instant(value);
        } else if parameter.eq_ignore_ascii_case(X_AMZ_EXPIRES) {
            window = value.parse::<u64>().ok().map(Duration::from_secs);
        }
    }
    let (Some(signed_at), Some(window)) = (signed_at, window) else {
        return false;
    };
    to_the_second(now)
        .duration_since(signed_at)
        .is_ok_and(|elapsed| elapsed > window)
}

/// The query parameter a presigned URL states its signing instant in — the same stamp a
/// header-signed request states in [`X_AMZ_DATE`].
const X_AMZ_DATE_PARAMETER: &str = "X-Amz-Date";

/// The one author-written operation that refuses a request whose signing window has passed.
///
/// Named from `Service::override_operation`, which the router resolves before it runs
/// anything, so the refusal is reached whichever operation the request addressed — and
/// whether that operation is implemented or still scaffolded.
pub struct SignatureExpired;

impl SignatureExpired {
    /// Whether `req` is a request this operation refuses: header-signed, and presented more
    /// than [`SIGNING_WINDOW`] after the instant it signed.
    pub fn refuses(req: &RtRequest) -> bool {
        expired(req, SystemTime::now()).is_some()
    }
}

impl ::smithy_server_runtime::ErasedOperation for SignatureExpired {
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // This operation stands in for whichever one the request addressed, and every
        // operation of this model declares the service's own SigV4 scheme, so the request
        // is still verified by the emulator's authentication layer before this runs.
        Some(&["aws.auth#sigv4"])
    }

    fn run<'r>(
        &'r self,
        svc: &'r dyn ::smithy_server_runtime::Service,
        req: &'r RtRequest,
        _ctx: &'r ::smithy_server_runtime::OperationContext<'r>,
    ) -> ::smithy_server_runtime::BoxFuture<'r, RtResponse> {
        ::std::boxed::Box::pin(async move {
            // The refusal is rendered through the framework's own authentication-refusal
            // channel, so it carries the status that channel answers an unusable credential
            // with (403) and this service's protocol envelope; the code and the sentence are
            // this endpoint's.
            let now = SystemTime::now();
            let chosen = expired(req, now).unwrap_or_else(|| Refused {
                // Unreachable: the service names this operation only for a request
                // [`SignatureExpired::refuses`] admits. A request whose window closed
                // between the two reads is refused all the same, stating the clock it was
                // judged against.
                code: EXPIRED_SIGNATURE_CODE.to_string(),
                message: expired_signature_message(now, now),
            });
            svc.definition().refusal_response(
                ::aws_smithy_schema_server::ProtocolError::Unauthenticated {
                    code: EXPIRED_SIGNATURE_CODE,
                    message: "the signature over this request has expired",
                },
                Some(chosen),
                req,
            )
        })
    }
}

/// This service's model-derived half with the authentication layer's verdict about a
/// request's INSTANT restated as this endpoint words it (see the module docs).
///
/// Identity, the routing table, the protocol and every other rendering come from the wrapped
/// definition untouched — nothing model-derived is restated here — and so does every refusal
/// but the one: a verdict about a credential, a signature or a body keeps the words it
/// arrived with, whoever chose them.
pub struct SignatureExpiryDefinition<D> {
    inner: D,
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition> SignatureExpiryDefinition<D> {
    /// Wrap a service's definition.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition>
    ::smithy_server_runtime::ErasedServiceDefinition for SignatureExpiryDefinition<D>
{
    fn identity(&self) -> &::smithy_server_runtime::ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ::smithy_server_runtime::ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &::smithy_server_runtime::OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        req: &RtRequest,
    ) -> RtResponse {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        // The authentication layer's own verdict about the request's instant: its window is
        // wider than this endpoint's, so a request it refuses is one this endpoint refuses
        // too — and for the same reason, which it states in its own words. A request whose
        // stamp this cannot read keeps the words the layer gave it rather than being
        // refused for an instant nothing read.
        let restated = match &error {
            ::aws_smithy_schema_server::ProtocolError::Unauthenticated { code, .. }
                if *code == REPORTED_REQUEST_TIME_SKEW =>
            {
                expired(req, SystemTime::now())
            }
            _ => None,
        };
        self.inner.refusal_response(error, restated.or(chosen), req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> ::smithy_server_runtime::WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}
