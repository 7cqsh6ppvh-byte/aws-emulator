// SPDX-License-Identifier: CC0-1.0

//! The ROUTE that answers at the account's published CAPTCHA integration URL.
//!
//! `ListAPIKeys` and `GetWebACL` report `ApplicationIntegrationURL` for a client to LOAD the
//! CAPTCHA and challenge JavaScript integration from, and this emulator publishes that
//! address on its own endpoint ([`crate::state::application_integration_url`]) because AWS
//! serves its own integration on a host this emulator neither owns nor answers on. This
//! module is the other half of that address: the claim that says a fetch of it is this
//! service's to answer, and the answer itself — the document of the entry point the path
//! names ([`crate::state::integration_asset`]), and a document saying there is none for an
//! entry point this integration does not publish.
//!
//! The fetch carries no credential and names no modelled operation: an integration URL is
//! loaded by whatever browser, build step or probe holds it — a page embeds it in a script
//! element, which sends no signature — exactly as AWS serves its own integration host. So the
//! claim is on the PATH this service itself publishes, and the answer is a web document rather
//! than a modelled API envelope. What is served is the same static document for every caller:
//! it carries nothing of the account's own state, no key and no value from the request, so a
//! reader of it learns only what WAF publishes for a page to load.
//!
//! Only a READ is claimed and only a read is answered ([`claimed`]): the integration is a
//! document a client fetches, so a request with any other method is left to the answer it
//! would otherwise get rather than served here.
//!
//! Nothing here reads or writes this service's store: the integration is a property of the
//! ACCOUNT, so what is served is the same for every caller and loading it changes nothing a
//! later caller sees.

use smithy_server_runtime::http;

/// The status a fetch of the integration is answered under: the document of an entry point
/// this integration publishes, and a document saying there is none for every other path
/// under it.
const ENTRY_POINT_FOUND: u16 = 200;

/// See [`ENTRY_POINT_FOUND`].
const ENTRY_POINT_NOT_FOUND: u16 = 404;

/// The media type the answer for an entry point this integration does not publish is served
/// as, and the document itself: one sentence carrying nothing from the request, so a fetch of
/// an address this integration does not serve learns only that.
const NOT_FOUND_MEDIA_TYPE: &str = "text/plain";

/// See [`NOT_FOUND_MEDIA_TYPE`].
const NOT_FOUND_DOCUMENT: &str = "This WAF client application integration serves no such entry point.\n";

/// Whether `parts` addresses this account's CAPTCHA application integration: a `GET` (or the
/// `HEAD` that asks only what is there) of the path
/// [`crate::state::application_integration_url`] publishes, or of a path under it.
pub fn claimed(parts: &http::request::Parts) -> bool {
    (parts.method == http::Method::GET || parts.method == http::Method::HEAD)
        && crate::state::addressed_integration(&parts.uri.to_string()).is_some()
}

/// The document a fetch of `req` loads from this account's integration, or `None` when `req`
/// addresses no integration of this account — which leaves the request to the answer it would
/// otherwise get.
pub fn answer(
    req: &::aws_smithy_runtime_api::http::Request,
) -> Option<::aws_smithy_runtime_api::http::Response> {
    let body_wanted = match req.method() {
        "GET" => true,
        "HEAD" => false,
        _ => return None,
    };
    let entry_point = crate::state::addressed_integration(req.uri())?;
    let (status, media_type, document) = match crate::state::integration_asset(entry_point) {
        Some(asset) => (ENTRY_POINT_FOUND, asset.media_type, asset.content),
        None => (
            ENTRY_POINT_NOT_FOUND,
            NOT_FOUND_MEDIA_TYPE,
            NOT_FOUND_DOCUMENT,
        ),
    };
    served_document(status, media_type, document, body_wanted)
}

/// One answer of this plane: `document` as a web document of `media_type` under `status`,
/// with the body left out for the `HEAD` that asks only what is there (`body_wanted` false)
/// while still reporting the document's own size.
///
/// `None` only when `status` is not a status code at all, which leaves the request to the
/// answer it would otherwise get.
fn served_document(
    status: u16,
    media_type: &str,
    document: &str,
    body_wanted: bool,
) -> Option<::aws_smithy_runtime_api::http::Response> {
    let body = if body_wanted {
        document.as_bytes().to_vec()
    } else {
        Vec::new()
    };
    let mut response = ::aws_smithy_runtime_api::http::Response::new(
        ::aws_smithy_runtime_api::http::StatusCode::try_from(status).ok()?,
        ::aws_smithy_types::body::SdkBody::from(body),
    );
    let headers = response.headers_mut();
    headers.insert("content-type", media_type.to_string());
    // The size of the document itself, which is what a `HEAD` of it reports with no body.
    headers.insert("content-length", document.len().to_string());
    // The document is served from this emulator's own origin, so the type it announces is
    // the only type it may be treated as.
    headers.insert("x-content-type-options", "nosniff");
    Some(response)
}
