// SPDX-License-Identifier: CC0-1.0

//! The AWS credential a request that arrived on a DOMAIN's OWN listener presents, and whether
//! it VERIFIED.
//!
//! The emulator's front door verifies a signed request before any service serves it: the
//! router asks its own authenticator, and a request whose signature does not check out never
//! reaches a handler. A domain publishes a listener of its own
//! ([`crate::state::domain_plane`]) and the core hands that socket's requests straight to the
//! handler — the core owns the socket and its TLS, and the handler owns the credential — so
//! this surface has to ask the SAME question itself. Without it, a caller that merely writes
//! the SigV4 scheme into an `Authorization` header would be read as the principal the access
//! key id in it names, which is a caller the front door refuses.
//!
//! So the one reading this module performs is: ask the emulator's own authenticator
//! ([`SigV4Authenticator`], the very one the router is built with) to verify the request —
//! over the method, the URI, the headers and the body as they arrived — and answer whether it
//! did. A request whose credential did not verify is reported as presenting NO AWS credential
//! at all, so the cluster and the IAM decision treat it exactly as they treat an unsigned one
//! ([`super::answered`]) rather than promoting it to a named principal.
//!
//! Two configurations, and the answer tracks the front door in both:
//!
//! * request authentication ON (`--auth on`): the signature is verified here, as the router
//!   verifies it there. The credentials this emulator's OPERATIONS created live in the
//!   router's own credential store, which this socket holds no handle onto, so a request
//!   signed with one of those verifies at the front door and is read here as carrying no
//!   credential — this surface fails closed rather than trusting an access key id it cannot
//!   check;
//! * request authentication OFF (the default): nothing verifies a signature anywhere in the
//!   emulator — the router registers no authenticator at all — so the credential a request
//!   presents is read here exactly as the front door reads it, by the scheme it presents.

use ::emulator_server::{CredentialStore, RequestAuthenticator, SigV4Authenticator};

/// Whether `req`, which arrived on a domain's own listener, presents an AWS credential this
/// surface may resolve a principal from: see the module docs.
///
/// `signing_name` is the credential scope a client signs a request to this address with, which
/// is the one the address was published under ([`crate::state::domain_plane`]).
pub(super) fn presents_verified_sigv4(req: &::http::Request<Vec<u8>>, signing_name: &str) -> bool {
    verified(
        req,
        signing_name,
        ::emulator_server::request_authentication::authentication_enabled(),
    )
}

/// The reading itself, with `enforced` saying whether this process verifies signatures at all
/// — taken from the process-wide switch by the caller above, and passed in here so both
/// answers are decidable without it.
fn verified(req: &::http::Request<Vec<u8>>, signing_name: &str, enforced: bool) -> bool {
    let presents = super::presents_sigv4(
        req.headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        &req.uri().to_string(),
    );
    if !enforced {
        return presents;
    }
    if !presents {
        return false;
    }
    // The authenticator the router itself is built with, so one credential is verified against
    // one set of keys however it arrives. A process that registered none verifies nothing,
    // which is a request this surface reads as carrying no credential.
    let Some(authenticator) = SigV4Authenticator::minted_credentials() else {
        return false;
    };
    let Some(parts) = signed_parts(req) else {
        return false;
    };
    authenticator
        .verify(&parts, req.body(), signing_name, &CredentialStore::default())
        .is_ok()
}

/// The request AS IT ARRIVED, in the form the authenticator verifies: its method, its URI and
/// its headers, which are what a signature covers beside the body.
///
/// Rebuilt rather than cloned because the request is borrowed and `http::Request` is not
/// `Clone`; a request this rebuild cannot take apart is one no signature could be checked
/// over, and is reported as presenting nothing.
fn signed_parts(req: &::http::Request<Vec<u8>>) -> Option<::http::request::Parts> {
    let mut rebuilt = ::http::Request::builder()
        .method(req.method().clone())
        .uri(req.uri().clone());
    for (name, value) in req.headers() {
        rebuilt = rebuilt.header(name, value);
    }
    Some(rebuilt.body(()).ok()?.into_parts().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request to a domain's listener carrying `authorization`, with the body and URI a
    /// client of this plane sends.
    fn presented(authorization: Option<&str>) -> ::http::Request<Vec<u8>> {
        let mut rebuilt = ::http::Request::builder()
            .method("POST")
            .uri("/catalogue/_search");
        if let Some(authorization) = authorization {
            rebuilt = rebuilt.header("authorization", authorization);
        }
        rebuilt
            .body(b"{}".to_vec())
            .expect("the request is well formed")
    }

    /// RULE: with nothing verifying a signature in this process, the credential a request
    /// presents is read by the scheme it presents — the front door's own reading — and a
    /// request presenting none presents none.
    #[test]
    fn a_request_is_read_as_the_front_door_reads_it() {
        assert!(
            !::emulator_server::request_authentication::authentication_enabled(),
            "case \"the test process\": expected request authentication to be off, which is \
             what the rows below are about"
        );
        let rows: [(&str, Option<&str>, bool); 4] = [
            ("no Authorization header at all", None, false),
            ("a Basic credential", Some("Basic dXNlcjpwYXNz"), false),
            (
                "a SigV4 credential",
                Some(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
                     SignedHeaders=host, Signature=0",
                ),
                true,
            ),
            (
                "a SigV4 credential, scheme written in another case",
                Some(
                    "aws4-hmac-sha256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
                     SignedHeaders=host, Signature=0",
                ),
                true,
            ),
        ];
        for (case, authorization, expected) in rows {
            let answered = presents_verified_sigv4(&presented(authorization), "es");
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected}, got {answered}"
            );
        }
    }

    /// RULE: where this process DOES verify signatures, a credential that does not verify is
    /// read as no credential at all — the fail-closed direction, which is what keeps a caller
    /// the front door would refuse from being promoted to the principal its access key id
    /// names.
    #[test]
    fn a_credential_that_does_not_verify_is_read_as_none() {
        // The keys this process would verify against, minted here so the rows below are
        // refused by the SIGNATURE CHECK rather than by a process that registered no
        // authenticator at all.
        let keys = SigV4Authenticator::for_this_process();
        let own_key = format!(
            "AWS4-HMAC-SHA256 Credential={}/20260101/us-east-1/es/aws4_request, \
             SignedHeaders=host, Signature=0",
            keys.access_key_id
        );
        let rows: [(&str, Option<&str>); 5] = [
            ("no Authorization header at all", None),
            ("a Basic credential", Some("Basic dXNlcjpwYXNz")),
            (
                "a SigV4 credential naming a key this emulator never minted",
                Some(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
                     SignedHeaders=host, Signature=0",
                ),
            ),
            (
                "a SigV4 credential naming another service's scope",
                Some(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
                     SignedHeaders=host, Signature=0",
                ),
            ),
            (
                "this emulator's OWN key id under a signature that is not its signature",
                Some(&own_key),
            ),
        ];
        for (case, authorization) in rows {
            let answered = verified(&presented(authorization), "es", true);
            assert!(
                !answered,
                "case {case:?}: expected the request to be read as presenting no credential, \
                 got {answered}"
            );
        }
    }
}
