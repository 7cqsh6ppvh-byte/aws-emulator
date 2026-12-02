// SPDX-License-Identifier: CC0-1.0

//! What every route that serves an ADDRESS this service published has in common: what makes a
//! request one of those opens, how it reads that address's path and query, and how it answers
//! one fetch of it.
//!
//! Two addresses are served this way — the notebook a session opens
//! ([`super::notebook_editor`]) and the connection endpoint of a session
//! ([`super::session_connection`]) — and both are reached the same way: a client follows a URL
//! this service minted, so the request names no modelled operation and carries its
//! authentication in the query the signer wrote. What it is answered with is therefore not an
//! API error envelope but a status with the document the address serves, or a line of text.
//!
//! ONE copy of those readings, so a change to any of them (how a segment is decoded, which
//! query fields make a request a pre-signed one) reaches every address this service publishes
//! rather than one of them.

use aws_smithy_runtime_api::http::{Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::http;

/// The method such an address is opened on, which is the method it is signed for.
pub const FETCH_METHOD: &str = "GET";

/// The media type an answer that is not the document the address serves carries: the address
/// is opened by a plain HTTP client rather than by an AWS SDK, so a refusal is a line of text
/// and no API error envelope.
pub const PLAIN_MEDIA_TYPE: &str = "text/plain; charset=utf-8";

/// One answer of such a route: the bytes, their media type and their length.
pub fn answer(status: u16, media_type: &str, body: Vec<u8>) -> RtResponse {
    let length = body.len();
    let mut response = RtResponse::new(answered_status(status), SdkBody::from(body));
    response
        .headers_mut()
        .insert("content-type", media_type.to_string());
    response
        .headers_mut()
        .insert("content-length", length.to_string());
    response
}

/// A status one of these routes answers with. Every call site passes a constant, so the
/// conversion cannot fail.
fn answered_status(code: u16) -> StatusCode {
    StatusCode::try_from(code).expect("a published address answers constant statuses")
}

/// Whether `uri` carries the SigV4 query authentication of a pre-signed request: the credential
/// scope and the signature [`smithy_server_runtime::UrlSigner`] puts on a URL it signs.
///
/// Presence is all this reads, and all it has to: the framework's own request authentication is
/// what VERIFIES such a request before any route runs — the signature over the method, the path
/// and the query, and the `X-Amz-Expires` window the signer wrote, a URL past which is refused.
/// What this test adds is that nothing which is not a pre-signed request is served from these
/// paths at all.
pub fn is_presigned(uri: &str) -> bool {
    const PRESIGNED_FIELDS: [&str; 2] = ["X-Amz-Credential", "X-Amz-Signature"];
    let query = uri.split_once('?').map(|(_, query)| query).unwrap_or("");
    PRESIGNED_FIELDS.iter().all(|field| {
        query.split('&').any(|pair| {
            pair.split_once('=')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(field))
        })
    })
}

/// The path segments of `uri`, percent-decoded — the same view of a path the signer built the
/// URL from, so an identifier or a file name that had to be encoded names the same thing here
/// as it does in the record. Empty segments are KEPT, so a path's own trailing separator is
/// part of what a route matches on.
pub fn decoded_segments(uri: &str) -> Vec<String> {
    uri.parse::<http::Uri>()
        .map(|parsed| {
            parsed
                .path()
                .strip_prefix('/')
                .unwrap_or_default()
                .split('/')
                .map(smithy_server_runtime::percent_decode)
                .collect()
        })
        .unwrap_or_default()
}

/// The value of one query field of `uri`, percent-decoded, or `None` when the request carries
/// no such field.
pub fn query_field(uri: &str, field: &str) -> Option<String> {
    let query = uri.split_once('?').map(|(_, query)| query)?;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == field).then(|| smithy_server_runtime::percent_decode(value))
    })
}
