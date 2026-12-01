// SPDX-License-Identifier: CC0-1.0

//! The locators this service publishes for a client to fetch or write later: the
//! pre-signed upload target of a user import job's CSV file, and the hosted UI
//! (classic) logo and style sheet of a level of a user pool.
//!
//! Each one is a URL that leads back to THIS emulator, and each one is paired
//! with the route that serves it (`crate::service`), so a locator this service
//! hands out and the request a client then makes with it cannot drift.

use super::*;

/// The first path segment of the locator a user import job's CSV is uploaded to.
/// Shared by the locator [`user_import_csv_upload_url`] hands out and by the
/// route that accepts the upload (`crate::service`), so the two cannot drift.
pub const USER_IMPORT_CSV_ROUTE: &str = "user-import-jobs";

/// How long the upload target of a user import job's CSV file stays signed.
///
/// The file is uploaded so that the job can import it, and a job that is not
/// started "within 24-48 hours" holds nothing to import any more
/// ([`JOB_EXPIRY_SPAN`], whose documented sentence this reads), so the target a
/// create hands out verifies for exactly as long as the job it belongs to can
/// still be started.
pub const USER_IMPORT_CSV_UPLOAD_URL_EXPIRY: Duration = JOB_EXPIRY_SPAN;

/// Where a client uploads the CSV file of the import job `job_id`:
/// `UserImportJobType.PreSignedUrl`, "The pre-signed URL target for uploading
/// the CSV file".
///
/// A PRE-SIGNED URL, which is what the member carries: it is query-signed with
/// SigV4 through the framework's own signer, so the URL arrives carrying
/// `X-Amz-Algorithm`, `X-Amz-Credential`, `X-Amz-Date`, `X-Amz-Expires`,
/// `X-Amz-SignedHeaders` and `X-Amz-Signature`, and a client can PUT the file to
/// it with no credential of its own — the whole point of the member. The
/// signature names the `PUT` and the path it was minted for, and the host is the
/// endpoint this emulator is reachable at rather than one only the real service
/// answers at, so the upload this service accepts on that same path (see
/// `crate::service`) is the upload the locator describes.
///
/// `None` for a request whose target cannot be signed, so no job reports a
/// locator that was never minted.
///
/// A client that follows the address sends the header the signature binds into
/// itself (`x-amz-content-sha256: UNSIGNED-PAYLOAD`, which the framework's signer
/// lists as a required header of a presigned write to a service outside the S3
/// family) and nothing else of its own; the write is served, and its signature
/// verified, by `crate::service::user_import_csv`.
pub fn user_import_csv_upload_url(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    user_pool_id: &str,
    job_id: &str,
) -> Option<String> {
    let path = format!("/{USER_IMPORT_CSV_ROUTE}/{user_pool_id}/{job_id}");
    let request = smithy_server_runtime::SignedUrlRequest::new(
        ::http::Method::PUT,
        SIGNING_NAME,
        &path,
    );
    match ctx
        .url_signer()
        .sign(request, USER_IMPORT_CSV_UPLOAD_URL_EXPIRY)
    {
        Ok(signed) => Some(signed.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(%error, "a user import CSV upload target could not be signed");
            None
        }
    }
}

/// The path segment under a user pool's level that the classic hosted UI serves
/// its logo image on. Shared by the locator [`hosted_logo_url`] hands out and by
/// the route that serves it (`crate::service`), so the two cannot drift.
pub const HOSTED_LOGO_FILE: &str = "assets/login_logo.png";

/// Where a client fetches the logo image stored for `client_id` of
/// `user_pool_id`: `UICustomizationType.ImageUrl`, "A URL path to the hosted
/// logo image of your UI customization".
///
/// A URL a BROWSER then fetches, so it is rooted at the endpoint of this
/// emulator the request being served reached
/// ([`reached_endpoint_authority`]) — this emulator serves the stored bytes on
/// that same path itself (see `crate::service`), so the locator leads back to
/// where the caller is already talking. A caller that resolves AWS's own
/// hostnames reaches no endpoint of this emulator and is published the
/// CloudFront distribution that fronts the POOL's hosted UI assets
/// ([`UserPool::hosted_ui_asset_distribution`]) instead, which is the authority
/// AWS itself publishes there
/// ([`UserPool::to_ui_customization_type`] chooses between the two).
///
/// `asset_host` is taken only when it LOOKS like a `host[:port]`, so no locator
/// is published with an empty or invented authority.
pub fn hosted_logo_url(asset_host: &str, user_pool_id: &str, client_id: &str) -> Option<String> {
    is_host_shaped(asset_host)
        .then(|| format!("https://{asset_host}/{user_pool_id}/{client_id}/{HOSTED_LOGO_FILE}"))
}

/// The path segment under a level's CSS VERSION that the classic hosted UI
/// serves its stored stylesheet on. Shared by the locator [`hosted_css_url`]
/// hands out and by the route that serves it (`crate::service`), so the two
/// cannot drift.
pub const HOSTED_CSS_FILE: &str = "assets/CSS/custom-css.css";

/// The token a TEMPLATED CSS locator carries where the version of the document
/// to fetch goes ([`hosted_css_url_template`]).
///
/// It is the literal text a caller substitutes the `CSSVersion` it holds into,
/// and it is not a version itself: it never satisfies
/// [`is_css_version_shaped`], so no document is served under it.
pub const HOSTED_CSS_VERSION_SEGMENT: &str = "{{css_version}}";

/// Which `CSSUrl` an answer that renders a hosted UI customization publishes
/// ([`UserPool::to_ui_customization_type`] is handed one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssLocator {
    /// The locator of the revision being ANSWERED: the stored `CSSVersion`
    /// stands in the version segment, so a READ names the very document it
    /// rendered ([`hosted_css_url`]).
    AtStoredVersion,
    /// The locator as a TEMPLATE, carrying the literal
    /// [`HOSTED_CSS_VERSION_SEGMENT`] token in place of a version, which is what
    /// a WRITE of the branding publishes ([`hosted_css_url_template`]).
    Templated,
}

/// Where a client fetches the CSS document stored for `client_id` of
/// `user_pool_id` at version `css_version`: the `CSSUrl` a READ of a hosted UI
/// customization reports beside the `CSSVersion` it is published under.
///
/// The stylesheet is published per pool, per app client and per CSS version,
/// and — exactly as the logo locator does ([`hosted_logo_url`]) — the URL is
/// rooted at the endpoint of this emulator the request being served reached
/// ([`reached_endpoint_authority`]), falling back to the CloudFront
/// distribution that fronts the POOL's hosted UI assets for the caller that
/// reaches no endpoint of this emulator. The version it names is the one the
/// document being answered is stored under, so a read locates the very document
/// it just rendered, and this emulator serves that document on the same path
/// itself (see `crate::service`).
///
/// `asset_host` is taken only when it LOOKS like a `host[:port]`, so no locator
/// is published with an empty or invented authority, and `css_version` only when
/// it has the form of a version this service mints.
pub fn hosted_css_url(
    asset_host: &str,
    user_pool_id: &str,
    client_id: &str,
    css_version: &str,
) -> Option<String> {
    if !is_css_version_shaped(css_version) {
        return None;
    }
    css_locator(asset_host, user_pool_id, client_id, css_version)
}

/// The same locator as a TEMPLATE, carrying the literal
/// [`HOSTED_CSS_VERSION_SEGMENT`] token where the version goes: the `CSSUrl` a
/// WRITE of a hosted UI customization reports.
///
/// A write states where the level's stylesheet is published rather than which
/// revision of it to fetch, so the version segment is left for the caller to
/// substitute the `CSSVersion` in force into — the one a later read of the same
/// level reports — and a client that keeps the locator keeps fetching the
/// current document across every later write instead of one pinned revision.
pub fn hosted_css_url_template(
    asset_host: &str,
    user_pool_id: &str,
    client_id: &str,
) -> Option<String> {
    css_locator(
        asset_host,
        user_pool_id,
        client_id,
        HOSTED_CSS_VERSION_SEGMENT,
    )
}

/// The one layout of a hosted UI CSS locator, with `version_segment` where the
/// version goes: `https://<assets>/<pool>/<level>/<version>/<file>`. ONE place
/// states it, so the locator a read publishes and the template a write publishes
/// cannot disagree about anything but that segment.
fn css_locator(
    asset_host: &str,
    user_pool_id: &str,
    client_id: &str,
    version_segment: &str,
) -> Option<String> {
    is_host_shaped(asset_host).then(|| {
        format!(
            "https://{asset_host}/{user_pool_id}/{client_id}/{version_segment}/{HOSTED_CSS_FILE}"
        )
    })
}

/// Whether `candidate` has the form of a `CSSVersionType` value this service
/// mints ([`version_stamp`]): a non-empty run of digits, which is what the CSS
/// locator carries as a path segment.
pub fn is_css_version_shaped(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 64
        && candidate.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether `host` is a non-empty `host[:port]` a locator may be rooted at.
///
/// The workspace's one reading of that question
/// ([`::service_common::data_plane_addressing::is_host_shaped`]), so a locator this service
/// publishes is rooted at every address form this emulator is reached at — an IPv6 literal,
/// which RFC 3986 brackets, included — and the readings of which host a request reached
/// ([`reached_endpoint_authority`]) and of which host a locator may name cannot disagree.
fn is_host_shaped(host: &str) -> bool {
    ::service_common::data_plane_addressing::is_host_shaped(host)
}
