// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS a consent session's `authorizationUrl` names.
//!
//! `StartOAuthSession` returns "a URL to send the user's browser to so they can grant
//! consent". AWS performs that step on the authorization server's own host — the customer's
//! external identity provider — which this emulator neither owns nor answers on, and which it
//! never dials. So the address it publishes is its OWN: the endpoint the start call arrived at
//! (`ctx.endpoint()`), followed by the path minted here, which names the stored session by its
//! handle. The composing lives in one place so the bytes a session reports are the bytes it
//! was stored with.
//!
//! This emulator serves NO page at that address. A consent page is a surface no caller can
//! authenticate — a browser holds no AWS credential to sign with — and the broker's modelled
//! API is the whole of what a workload drives: the consent step is answered by the end user
//! wherever their identity provider performs it, and its outcome reaches the broker through
//! `CompleteOAuthSessionBinding`, called from the handler at the session-binding URL.

/// The segment that names this service's consent plane, behind the reserved namespace segment
/// every plane this emulator addresses at its own front door is addressed under
/// (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`):
/// `/_aws/credentialbroker-oauth-consent/{handle}`.
pub const CONSENT_PLANE_SEGMENT: &str = "credentialbroker-oauth-consent";

/// The path the consent step of the session whose handle is `handle` is named at.
///
/// A handle carries only characters `SessionUri`'s pattern admits (`[a-zA-Z0-9-._~]`), every
/// one of which is already a path character, so nothing needs escaping.
pub fn consent_path(handle: &str) -> String {
    format!(
        "/{}/{CONSENT_PLANE_SEGMENT}/{handle}",
        ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE
    )
}

/// Where the consent step of ONE session is performed: the endpoint THIS emulator is served at
/// (`endpoint_base`, what `ctx.endpoint()` answers), followed by that session's own path.
///
/// Composed by the start call and STORED on the session, never rebuilt by a read:
/// `authorizationUrl` is an address a caller holds on to between the start call and the
/// consent step, so the bytes it reports have to be the same ones every later read sees.
///
/// The scheme is `https`, which is what the modelled `AuthorizationUrl` admits
/// (`^https://[^\s]+$`): this emulator's own data port serves TLS, and an address spelled any
/// other way would be one no client validating that pattern accepts.
pub fn authorization_url(endpoint_base: &str, handle: &str) -> String {
    let authority = endpoint_base
        .trim_end_matches('/')
        .split_once("://")
        .map_or(endpoint_base, |(_scheme, authority)| authority)
        .trim_end_matches('/');
    format!("https://{authority}{}", consent_path(handle))
}
