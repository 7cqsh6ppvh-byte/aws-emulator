// SPDX-License-Identifier: CC0-1.0

//! The credential a request to an import job's upload locator presents, and whether it
//! VERIFIED.
//!
//! The emulator's front door verifies a signed request before any service serves it: the
//! router asks its own authenticator, and a request whose signature does not check out never
//! reaches a handler. It does that for a request that resolves to an OPERATION — and a
//! request to the upload locator resolves to none by construction, because its path is in
//! neither of this service's protocol path spaces (see [`crate::service`]), so the router
//! hands it to the service's routing-error seam instead and no authenticator is asked. This
//! surface therefore has to ask the SAME question itself, before it writes anything: it is
//! write-capable, and without the question it would be served to anyone who can reach the
//! endpoint.
//!
//! What it asks is what the locator was published with: the SigV4 PRE-SIGNED credential the
//! URL carries in its own query ([`crate::state::import_job_upload_url`] signs it through the
//! framework's signer, for the `PUT` and the path it was minted for), or the `Authorization`
//! header a signing client writes instead. A request presenting neither is refused, and so is
//! one whose signature does not verify.
//!
//! A client follows a pre-signed URL by sending the URL and its body and nothing else — that
//! is the whole of what `PreSignedUrl` can tell it to do, and AWS's own pre-signed upload
//! takes no extra header — so the one header the framework's signer binds into a pre-signed
//! request to a service outside the S3 family is restored here rather than demanded of the
//! caller: see [`signed_parts`].
//!
//! Two configurations, and the answer tracks the front door in both, as it does wherever this
//! shape is used in the fleet (see
//! `service-com-amazonaws-opensearch-amazonopensearchservice`'s
//! `service::domain_rest::published_credential`):
//!
//! * request authentication ON: the signature is verified here, by the emulator's OWN
//!   authenticator against the key pair this process publishes — which is the pair the
//!   framework's signer signed the locator with — exactly as the router verifies a modelled
//!   operation's;
//! * request authentication OFF: nothing verifies a signature anywhere in the emulator, so
//!   the credential is read here as the front door reads it, by the presentation it carries.
//!
//! Which of the two it is, is asked of the PROCESS — `--auth on|off`, which the emulator's
//! own boot path records before any router is built (`core/router/src/main.rs`) — because the
//! routing-error seam this plane is served from carries no handle onto the emulator serving
//! the request, and the process-wide switch is then all there is to ask. That is the same
//! fallback the fleet's other self-checking planes take when they hold no handle.
//!
//! The capability the locator carries in its PATH is a separate question, asked after this one
//! and answered by the store: WHICH job a verified request may write (see
//! [`crate::state::import_job_of_upload_token`]).

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::emulator_server::request_authentication::presigned_payload_header;
use ::emulator_server::{RequestAuthenticator, SigV4Authenticator};

/// Whether `req` presents a credential this surface may serve a write for.
///
/// `signing_name` is the scope a client signs a request to this endpoint with, which is the
/// one the locator was signed under: this service's own.
pub(super) fn admits(req: &RtRequest, signing_name: &str) -> bool {
    // Which presentations carry a SigV4 credential at all is the workspace's one reading of
    // it, so this surface and the front door agree on what counts as presenting one.
    let presents = ::service_common::sigv4_presentation::presents_a_credential(
        req.headers().get(::http::header::AUTHORIZATION.as_str()),
        req.uri().split_once('?').map(|(_, query)| query),
    );
    if !presents {
        return false;
    }
    if !::emulator_server::request_authentication::authentication_enabled() {
        return presents;
    }
    // Past this guard the emulator DOES check signatures, so a request this surface cannot
    // check one for is not admitted: the fail-closed direction.
    let Some(authenticator) = SigV4Authenticator::minted_credentials() else {
        return false;
    };
    let Some(parts) = signed_parts(req, signing_name) else {
        return false;
    };
    // The credentials the locator could have been signed with: this process's published key
    // pair, which is what the framework's `UrlSigner` signs a URL of this emulator with. A
    // credential an operation created signs a request to a modelled operation, never a
    // locator this service published, so the store it would be looked up in is the empty one.
    authenticator
        .verify(
            &parts,
            req.body().bytes().unwrap_or_default(),
            signing_name,
            &::emulator_server::CredentialStore::default(),
        )
        .is_ok()
}

/// The request AS IT ARRIVED, in the form the authenticator verifies: its method, its URI and
/// its headers, which are what a signature covers beside the body — plus the payload marker
/// the locator's own signature states.
///
/// That marker (`x-amz-content-sha256: UNSIGNED-PAYLOAD`) is what the framework's signer binds
/// into a pre-signed request to a service outside the S3 family
/// ([`presigned_payload_header`]), and the signed URL is the whole of what a client of
/// `PreSignedUrl` is told to send, so a request that sent the URL and its body has presented
/// everything it was given. Restoring the marker the signature already states is what makes
/// that request verify; it widens nothing — it says the payload is not covered, which is what
/// the signature says of it, and the method, the path, the query, the host and the expiry are
/// still exactly what has to check out. A request that sent the header ITSELF keeps its own
/// value, so a client that deviated from the locator does not verify.
///
/// Rebuilt rather than converted because the runtime-API request the routing seam is handed is
/// not the `http` one the authenticator reads; a request this rebuild cannot take apart is one
/// no signature could be checked over, and is admitted by nothing.
fn signed_parts(req: &RtRequest, signing_name: &str) -> Option<::http::request::Parts> {
    let mut rebuilt = ::http::Request::builder()
        .method(req.method())
        .uri(req.uri());
    for (name, value) in req.headers().iter() {
        rebuilt = rebuilt.header(name, value);
    }
    if let Some((name, value)) = presigned_payload_header(signing_name, req.method()) {
        if req.headers().get(name).is_none() {
            rebuilt = rebuilt.header(name, value);
        }
    }
    Some(rebuilt.body(()).ok()?.into_parts().0)
}

#[cfg(test)]
mod tests {
    //! What [`admits`] answers where the emulator VERIFIES signatures, which no wire suite of
    //! this crate reaches: a router of a test registers no authenticator, so the switch those
    //! suites run under is the off one.

    use super::*;
    use ::emulator_server::request_authentication::{presign_url, PresignTarget};
    use ::std::time::{Duration, SystemTime};

    /// The endpoint the locator is published on, and the host a client presents it to.
    const ENDPOINT: &str = "https://mail-manager.localhost:9297";
    const HOST: &str = "mail-manager.localhost:9297";

    /// The scope a request to this endpoint is signed under: this service's signing name.
    const SIGNING_NAME: &str = "ses";

    /// The region the locator is signed for.
    const REGION: &str = "eu-west-1";

    /// A locator path of this service's upload plane.
    const PATH: &str = "/_aws/address-list-import-jobs/00112233445566778899aabbccddeeff";

    /// A locator of `path`, pre-signed as this emulator publishes one: the same signer the
    /// framework's `UrlSigner` uses, with the key pair this process publishes, for the `PUT`
    /// the plane serves.
    fn published(path: &str, signed_at: SystemTime, expires_secs: u64) -> String {
        let keys = SigV4Authenticator::for_this_process();
        let target = PresignTarget {
            endpoint: ENDPOINT,
            method: "PUT",
            signing_name: SIGNING_NAME,
            region: REGION,
            path,
            query: &[],
            headers: &[],
        };
        presign_url(
            &target,
            &keys.access_key_id,
            &keys.secret_access_key,
            signed_at,
            expires_secs,
        )
        .expect("the locator must sign")
    }

    /// The `PUT` a client makes of a locator: the URL exactly as it was handed out, the host
    /// it names, and the input file — and nothing else.
    fn followed(url: &str) -> RtRequest {
        let mut request = RtRequest::new(::aws_smithy_types::body::SdkBody::from(
            "alice@example.com\n",
        ));
        request.set_method("PUT").expect("PUT is a method");
        request.set_uri(url).expect("the locator is a URI");
        request.headers_mut().insert("host", HOST);
        request
    }

    /// RULE: where the emulator verifies signatures, this surface admits the locator it
    /// published, as a client follows one — and nothing else.
    #[test]
    fn a_published_locator_verifies_and_an_altered_one_does_not() {
        let now = SystemTime::now();
        let locator = published(PATH, now, 3600);
        // Rows: the locator as published, and the ways a presented one is not it — the
        // signature rewritten, the path it was signed for swapped for another, the presigning
        // query dropped, and a window that has already elapsed.
        let altered_signature = {
            let (head, signature) = locator
                .rsplit_once("X-Amz-Signature=")
                .expect("a pre-signed locator states its signature");
            let mut rewritten = signature.to_string();
            let last = rewritten.pop().unwrap_or('0');
            rewritten.push(if last == '0' { '1' } else { '0' });
            format!("{head}X-Amz-Signature={rewritten}")
        };
        let other_path = {
            let signed_elsewhere = published("/_aws/address-list-import-jobs/ffffffff", now, 3600);
            let query = signed_elsewhere
                .split_once('?')
                .map(|(_, query)| query.to_string())
                .unwrap_or_default();
            format!("{ENDPOINT}{PATH}?{query}")
        };
        let without_query = locator
            .split_once('?')
            .map_or(locator.clone(), |(path, _)| path.to_string());
        let expired = published(
            PATH,
            now.checked_sub(Duration::from_secs(7200))
                .unwrap_or(SystemTime::UNIX_EPOCH),
            3600,
        );
        let rows: [(&str, &str, bool); 5] = [
            ("the locator as published", locator.as_str(), true),
            ("its signature rewritten", altered_signature.as_str(), false),
            ("a signature of another path", other_path.as_str(), false),
            ("no presigning query at all", without_query.as_str(), false),
            ("a window that has elapsed", expired.as_str(), false),
        ];

        // The switch is restored BEFORE anything is asserted, so a failing row cannot leave
        // this process verifying signatures for the rest of the suite.
        ::emulator_server::set_authentication(true);
        let answered: Vec<(&str, bool, bool)> = rows
            .iter()
            .map(|(case, url, expected)| (*case, admits(&followed(url), SIGNING_NAME), *expected))
            .collect();
        ::emulator_server::set_authentication(false);

        for (case, admitted, expected) in answered {
            assert_eq!(
                admitted, expected,
                "case {case:?}: expected the surface to admit it = {expected}, got {admitted}"
            );
        }
    }

    /// With nothing verifying signatures anywhere in the emulator, the surface reads the
    /// credential as the front door does — by the presentation it carries.
    #[test]
    fn with_signatures_unverified_the_presentation_is_what_is_read() {
        let locator = published(PATH, SystemTime::now(), 3600);
        let without_query = locator
            .split_once('?')
            .map_or(locator.clone(), |(path, _)| path.to_string());
        assert!(
            admits(&followed(&locator), SIGNING_NAME),
            "a locator carrying the presigning query must be admitted"
        );
        assert!(
            !admits(&followed(&without_query), SIGNING_NAME),
            "a request presenting no credential at all must not be admitted"
        );
    }
}
