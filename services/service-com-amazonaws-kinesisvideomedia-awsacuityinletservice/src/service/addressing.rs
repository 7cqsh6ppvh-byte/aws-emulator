// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of how a call to this media endpoint is ADDRESSED, for both routes of
//! it.
//!
//! This crate serves two routes of one endpoint — the modelled `POST /getMedia`
//! ([`crate::ops::get_media`]) and the recorded `POST /putMedia` ingest beside it
//! ([`super::put_media`]) — and each of them has to settle the same three questions about
//! the request before it reads or writes a stream's media:
//!
//! - WHICH plane of this emulator the address it arrived on is
//!   ([`media_endpoint_served_at`]): a Kinesis Video Streams media API is bound on the
//!   address `GetDataEndpoint` announces for the media endpoint that serves it — "You must
//!   first call the `GetDataEndpoint` API to get an endpoint. Then send the `GetMedia`
//!   requests to this endpoint using the `--endpoint-url` parameter", with this service's
//!   own `InvalidEndpointException` stating it from the data side — so a request for one of
//!   these routes that reached another plane's address reached an endpoint that binds no
//!   operation for its path;
//! - WHOSE stream that address serves ([`serves_the_addressed_stream`]): an endpoint is
//!   discovered PER STREAM ("Gets an endpoint for a specified stream"), so the address a
//!   caller was handed serves that one stream and a call there naming another stream used
//!   the wrong endpoint;
//! - WHICH of the two stream identifiers names the stream the call addresses
//!   ([`exactly_one_stream_identifier`]): the two name one resource, so a request carrying
//!   both says nothing about which to believe and one carrying neither names no stream at
//!   all.
//!
//! Each question is answered here ONCE, against the record the control plane keeps of the
//! addresses it announced, so the two routes of this one endpoint cannot drift on where
//! they are served, on whose media they serve, or on how a request names its stream. What
//! each route ANSWERS with still differs — the modelled read states the class declared for
//! a caller that used the wrong endpoint ([`super::wrong_endpoint`]), the recorded ingest
//! front end refuses a stream its address does not serve as the unresolvable stream it is —
//! and that difference lives with each route, not in the reading above.

use std::borrow::Cow;

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::service_com_amazonaws_kinesisvideo_kinesisvideo_20170930::state as control_plane;

/// The ADDRESS one request arrived on: the URI it names and the `Host` header it carried.
///
/// The two things every question below is answered from, read off a request ONCE —
/// whichever of the two forms this crate is handed it in, the buffered
/// [`::http::request::Parts`] a modelled handler is given or the runtime-API
/// [`RtRequest`] the ingest front end serves — so a route cannot differ from its sibling
/// in how it presents the address to the readings below.
#[derive(Debug, Clone)]
pub struct RequestAddress<'a> {
    /// The request target, as the caller wrote it.
    uri: Cow<'a, str>,
    /// The `Host` header, for a request that carries one that is text at all.
    host: Option<&'a str>,
}

impl<'a> RequestAddress<'a> {
    /// The address a runtime-API request arrived on — the form the ingest front end and
    /// the service's routing seams are handed.
    pub fn of_request(req: &'a RtRequest) -> Self {
        Self {
            uri: Cow::Borrowed(req.uri()),
            host: req.headers().get(::http::header::HOST.as_str()),
        }
    }

    /// The address the request these `parts` came from arrived on — the form a modelled
    /// handler reads through its operation context.
    pub fn of_parts(parts: &'a ::http::request::Parts) -> Self {
        Self {
            uri: Cow::Owned(parts.uri.to_string()),
            host: parts
                .headers
                .get(::http::header::HOST)
                .and_then(|value| value.to_str().ok()),
        }
    }

    /// The request target the caller wrote, which carries the authority for a request sent
    /// in absolute form.
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// The `Host` header the caller stated, when it stated one.
    pub fn host(&self) -> Option<&str> {
        self.host
    }
}

/// Whether the ADDRESS a request arrived on is one THIS media endpoint's routes are served
/// at: the address announced for it.
///
/// Which plane an address IS comes from the control plane that announced it
/// ([`control_plane::published_plane`]): this emulator knows the plane of the addresses it
/// published and of no others, so a request that reached a host NAMING a service — a
/// caller resolving AWS's own hostnames rather than an address this emulator handed out —
/// is left to the route's own claim.
///
/// A caller that skipped discovery and sent the call to the control-plane front door, or
/// that cached the archived-media endpoint's address, reached an endpoint that binds no
/// operation for this route's path, and each route answers it as the unroutable request it
/// is with nothing resolved, read or ingested.
pub fn media_endpoint_served_at<Eng: Send + Sync + 'static>(
    engine: &Eng,
    address: &RequestAddress<'_>,
) -> bool {
    let Some(authority) = ::service_common::data_plane_addressing::reached_emulator_endpoint(
        address.uri(),
        address.host(),
    ) else {
        return true;
    };
    control_plane::published_plane(engine, &authority) == Some(control_plane::DataPlane::Media)
}

/// Whether the address a request arrived on is the media endpoint OF the stream whose ARN
/// is `stream_arn`.
///
/// An endpoint is discovered PER STREAM — `GetDataEndpoint` takes `StreamName`/`StreamARN`
/// so that "an endpoint for a specified stream" is what it reports — so the address a
/// caller was handed serves that one stream, and a call there naming another stream used
/// the wrong endpoint.
///
/// WHICH stream an address was announced for comes from the control plane that announced it
/// ([`control_plane::endpoint_serves_stream`]), so an address this emulator published
/// nothing at carries no stream to check against and nothing here narrows it.
pub fn serves_the_addressed_stream<Eng: Send + Sync + 'static>(
    engine: &Eng,
    address: &RequestAddress<'_>,
    stream_arn: &str,
) -> bool {
    control_plane::endpoint_serves_stream(engine, address.uri(), address.host(), stream_arn)
}

/// Whether a request named EXACTLY one identifier of the stream it addresses, or the
/// sentence the pair it did name is refused with.
///
/// A stream is named by its name or by its ARN — "If you don't specify the streamName, you
/// must specify the streamARN" — and the two name one resource, so a request carrying both
/// says nothing about which to believe and a request carrying neither names no stream at
/// all. Both ways of missing it are refused as the invalid argument they are, in the one
/// vocabulary each route states its refusals in.
///
/// `name_identifier` and `arn_identifier` are how the ROUTE spells the pair it read: the
/// modelled read names the two input members, the recorded ingest front end the two
/// headers a producer addresses its session in. Nothing else of the request belongs in the
/// sentence.
pub fn exactly_one_stream_identifier(
    name: Option<&str>,
    arn: Option<&str>,
    name_identifier: &str,
    arn_identifier: &str,
) -> Result<(), String> {
    match (name, arn) {
        (Some(_), None) | (None, Some(_)) => Ok(()),
        (Some(_), Some(_)) => Err(format!(
            "Only one of {name_identifier} and {arn_identifier} may be specified."
        )),
        (None, None) => Err(format!(
            "Either {name_identifier} or {arn_identifier} must be specified."
        )),
    }
}
