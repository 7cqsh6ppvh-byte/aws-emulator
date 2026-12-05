// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of the absolute URL this service ANNOUNCES for a resource — the address a
//! caller is handed to address that resource with afterwards.
//!
//! Three answers of this service carry such a URL: the `Location` header of a created bucket
//! (`CreateBucketOutput$Location`, "the global endpoint URL" of the new bucket), the
//! `Location` element of an assembled object (`CompleteMultipartUploadOutput$Location`, "the
//! URI that identifies the newly created object") and the `Location` of a browser-form
//! upload's `PostResponse`. Each is an address the client DIALS next — SDK redirect handling,
//! CLI tooling, or any code that hands the completed object's URI on.
//!
//! Such a URL has to lead back to the endpoint this emulator is serving the request on.
//! Amazon's own value names a host under `amazonaws.com`, which resolves away from this
//! process: a client that follows it leaves the emulator and talks to public AWS, where the
//! bucket and the object do not exist, or — in a sandbox with no egress — fails to connect at
//! all. So the host, and with it the scheme and the port, is the emulator's own
//! ([`announced_base`]), and only the PATH beneath it is what the request named.
//!
//! Beneath that host the bucket a CREATE and a form upload announce is addressed PATH-STYLE,
//! whichever style the request itself used: "both the virtual-hosted-style requests and the
//! path-style requests are supported" (`GetObject`'s own documentation), and a bucket's name
//! is a label of a published AWS hostname rather than of the one endpoint this emulator
//! answers on — so the path-style address is the form that is served wherever the endpoint is
//! reached.
//!
//! The assembled object's `Location` is the exception, because the member publishes a FORM and
//! not merely a reachable address — and only as far as the endpoint this emulator is reached at
//! can carry that form: see [`announced_object_uri`].

use ::smithy_server_runtime::{http, OperationContext};

/// The scheme every URL this service announces carries when the endpoint it is rooted on names
/// none: `EndpointUrl` admits only an absolute `https` URL, so this stands in for nothing the
/// core reports.
const DEFAULT_SCHEME: &str = "https:";

/// [`DEFAULT_SCHEME`] with the `//` that separates it from an authority, which is how
/// [`announced_base`] carries a scheme.
const DEFAULT_SCHEME_WITH_SEPARATOR: &str = "https://";

/// The base URL — `scheme://host[:port]`, no path — every URL this service announces is
/// rooted on: the endpoint serving THIS request.
///
/// `ctx.endpoint()` is "the base URL a later request addresses… Callers send normally signed
/// requests to it", so it is the authoritative answer and the one this falls back on. Ahead
/// of it comes the emulator's own endpoint the request REALLY reached, read through the
/// tree's one reading of that question
/// (`service_common::data_plane_addressing::reached_emulator_endpoint`): a client configured
/// with one local endpoint URL resolves nothing else, so it is handed back the very address
/// it is already talking to, port included. That reading answers `None` for a host that names
/// a service — which every published S3 hostname does, the virtual-hosted address of a bucket
/// included — and such a request is answered the address this process is served at.
pub fn announced_base(ctx: &OperationContext<'_>) -> String {
    let endpoint = ctx.endpoint();
    // Without the trailing slash, which would double the separator in front of the path a
    // caller appends below.
    let base = endpoint.as_str().trim_end_matches('/');
    // The base's own authority, read through the same shared reading rather than a second
    // split of a URL in this crate; the scheme is whatever precedes it. `EndpointUrl` admits
    // only an absolute `https` URL, so the default stands in for nothing the core reports.
    let served = ::service_common::data_plane_addressing::url_authority(base);
    let scheme = match base.strip_suffix(served) {
        Some(scheme) if !scheme.is_empty() => scheme,
        _ => DEFAULT_SCHEME_WITH_SEPARATOR,
    };
    let authority = reached_emulator_endpoint(ctx.parts())
        .or_else(|| served_endpoint_authority(base))
        .unwrap_or_else(|| served.to_string());
    format!("{scheme}{authority}")
}

/// The absolute URL this emulator announces for the bucket named `bucket`, or — when
/// `key_path` names one — for the object at that key in it.
///
/// `key_path` is the key as a URI PATH, percent-encoded per segment by the caller
/// (`crate::state::url_encoded_key`), so a key prefix's `/` separators stay path separators;
/// the empty string addresses the bucket itself, which is the URL a create announces.
pub fn announced_bucket_url(ctx: &OperationContext<'_>, bucket: &str, key_path: &str) -> String {
    let base = announced_base(ctx);
    match key_path.is_empty() {
        // `https://<endpoint>/<bucket>/` addresses the BUCKET itself, which is what a create
        // announces: the trailing slash is what makes it that address rather than a key.
        true => format!("{base}/{bucket}/"),
        false => format!("{base}/{bucket}/{key_path}"),
    }
}

/// The URI this emulator announces for the object at `key` in `bucket`: the whole object key
/// as ONE percent-encoded path segment, under the bucket addressed the way the endpoint
/// serving the request can be addressed — as the leading LABEL of its host, the VIRTUAL-HOSTED
/// form `CompleteMultipartUploadOutput$Location` publishes, or as the first PATH segment
/// beneath an authority no label can be prefixed to.
///
/// "The URI that identifies the newly created object" is published in that form — Amazon S3's
/// own value for an assembled object names the bucket as a host-name label
/// (`http://<bucket>.s3.<region>.amazonaws.com/<key>`) and percent-encodes the key per UTF-8
/// code value, so a `/` inside a key prefix appears as `%2F` rather than as a path separator.
/// The two together are what makes the value safe to hand straight to an HTTP fetch: a key
/// carrying a separator or any other reserved character addresses the same object it was
/// stored at rather than a different one.
///
/// Only the HOST is this emulator's rather than AWS's ([`announced_base`]), for the reason the
/// module header gives — a URL under `amazonaws.com` resolves away from this process — and the
/// bucket label in front of it is the virtual-hosted address of that same endpoint, which is
/// an address this service itself claims and serves (`super::addressed_in_host`).
///
/// That form needs an authority that is a NAME: a label is prefixed to a DNS name, and the
/// result is a name a resolver answers. An endpoint reached at an IP ADDRESS has no name to
/// prefix one to — `<bucket>.127.0.0.1:9297` is no address at all, and a client that fetches
/// the value resolves nothing — so such an endpoint is published the PATH-STYLE address of the
/// same object, "both the virtual-hosted-style requests and the path-style requests are
/// supported" (`GetObject`'s own documentation) and this member publishes the URI the object is
/// identified by, which above all has to be one a client can fetch it at. Only the ADDRESSING
/// STYLE differs: the key is the same one percent-encoded path segment either way, so the value
/// still addresses the object it was stored at whatever the key carries.
pub fn announced_object_uri(ctx: &OperationContext<'_>, bucket: &str, key: &str) -> String {
    let base = announced_base(ctx);
    let (scheme, authority) = match base.split_once("//") {
        Some((scheme, authority)) => (scheme, authority),
        // `announced_base` builds `<scheme>//<authority>` and its scheme defaults to
        // [`DEFAULT_SCHEME`], so this is unreachable; a value carrying no separator is taken
        // whole as the authority under that same default rather than answered without a
        // scheme, which no client could fetch.
        None => (DEFAULT_SCHEME, base.as_str()),
    };
    let path = crate::state::url_encoded_key(key);
    match authority_names_a_host(authority) {
        true => format!("{scheme}//{bucket}.{authority}/{path}"),
        false => format!("{scheme}//{authority}/{bucket}/{path}"),
    }
}

/// Whether `authority` names a HOST a label can be prefixed to — a name, rather than the IP
/// address of an interface.
///
/// An IP literal names no zone and admits no further label (`announced_zone_of_authority`
/// carries the same reading of an authority for the names a service announces), so a
/// virtual-hosted address cannot be composed out of one. The host is read off the authority
/// through the tree's one reading of that question
/// (`service_common::data_plane_addressing::host_only`), with the brackets and any zone id an
/// IPv6 literal carries removed, since neither is part of an address a resolver answers.
fn authority_names_a_host(authority: &str) -> bool {
    let host = ::service_common::data_plane_addressing::host_only(authority)
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split('%')
        .next()
        .unwrap_or_default();
    !host.is_empty() && host.parse::<::std::net::IpAddr>().is_err()
}

/// The EMULATOR'S OWN endpoint this request reached — an address or a loopback name, which is
/// what a client configured with one local endpoint URL sends — and `None` for a request
/// whose host names a service, which is a client that resolves AWS's own hosts.
///
/// The tree's one reading of that question
/// (`service_common::data_plane_addressing::reached_emulator_endpoint`), so this service
/// writes no second rule for which host is the emulator's own.
fn reached_emulator_endpoint(parts: &http::request::Parts) -> Option<String> {
    ::service_common::data_plane_addressing::reached_emulator_endpoint(
        &parts.uri.to_string(),
        super::request_host(parts),
    )
}

/// The `host[:port]` this emulator is SERVED at, or `None` for one served on no port at all —
/// the tree's one reading of that question
/// (`service_common::data_plane_addressing::served_endpoint_authority`).
fn served_endpoint_authority(served_base: &str) -> Option<String> {
    ::service_common::data_plane_addressing::served_endpoint_authority(served_base)
}
