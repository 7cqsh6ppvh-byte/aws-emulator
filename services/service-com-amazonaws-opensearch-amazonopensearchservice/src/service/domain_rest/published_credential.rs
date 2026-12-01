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
//! over the method, the URI, the headers and the body as they arrived, against the CREDENTIALS
//! THAT EMULATOR HOLDS — and answer whether it did. A request whose credential did not verify
//! is reported as presenting NO AWS credential at all, so the cluster and the IAM decision
//! treat it exactly as they treat an unsigned one ([`super::answered`]) rather than promoting
//! it to a named principal.
//!
//! The credentials it is verified against are the ones the EMULATOR SERVING the request holds:
//! its published key pair and every credential its operations created — the session an
//! `sts:AssumeRole` vended among them, which is the credential a client of a domain whose
//! fine-grained access control names an IAM role as its master user signs with. They are
//! reached through the handle onto that emulator the listener was opened with
//! ([`crate::state::domain_plane`]), because a request on this surface has no operation context
//! of its own: the framework's own context constructor over that handle is what vends the
//! credential store, the seam another data plane of this emulator reaches it through as well
//! (`service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice`'s
//! `service::graphql_api::role_session`). Verifying against anything less would refuse every
//! credential this emulator itself minted, which is every caller such a domain has.
//!
//! Two configurations, and the answer tracks the front door in both:
//!
//! * request authentication ON: the signature is verified here, as the router verifies it
//!   there, against the same credentials;
//! * request authentication OFF: nothing verifies a signature anywhere in the emulator — the
//!   router registers no authenticator at all — so the credential a request presents is read
//!   here exactly as the front door reads it, by the scheme it presents.
//!
//! Which of the two this is, is asked of the HANDLE onto the emulator serving the request
//! rather than of the process: a host that embeds this emulator switches request
//! authentication on its own router ([`EmbeddedEmulator`] carries what that router VENDS), and
//! a surface that read the process-wide switch instead would check a signature no front door
//! of that emulator checks, or skip one it does. A surface holding no handle at all can verify
//! nothing, so it reports the credential as not presented wherever signatures are checked —
//! the fail-closed direction, which is what keeps a caller the front door would refuse from
//! being promoted to the principal its access key id names.

use ::emulator_server::{RequestAuthenticator, SigV4Authenticator, VendedCredentials};
use ::smithy_server_runtime::{EmbeddedEmulator, OperationContext, ServiceIdentity};

/// This service's own identity, as its model publishes it (`smithy_query(query="service_info")`:
/// the service shape and its `sigv4Name`). It names the context this module builds to reach the
/// credentials the emulator serving the request holds; nothing of it travels on the wire.
const SERVICE_SHAPE_ID: &str = "com.amazonaws.opensearch#AmazonOpenSearchService";

/// Whether `req`, which arrived on a domain's own listener, presents an AWS credential this
/// surface may resolve a principal from: see the module docs.
///
/// `signing_name` is the credential scope a client signs a request to this address with, which
/// is the one the address was published under ([`crate::state::domain_plane`]).
///
/// `served_through` is the handle onto the emulator serving the request — the one the listener
/// was opened with — and `None` only for a caller that holds none, which can verify nothing.
pub(super) fn presents_verified_sigv4(
    req: &::http::Request<Vec<u8>>,
    signing_name: &'static str,
    served_through: Option<&EmbeddedEmulator>,
) -> bool {
    let presents = super::presents_sigv4(
        req.headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        &req.uri().to_string(),
    );
    if !presents {
        return false;
    }
    if !verifies_signatures(served_through) {
        return presents;
    }
    // Past this guard the emulator DOES check signatures, so a surface that cannot check one is
    // not the surface that admits: a request is read as presenting no credential rather than as
    // the principal its access key id names.
    let Some(served_through) = served_through else {
        return false;
    };
    verified(req, signing_name, served_through)
}

/// Whether the emulator `served_through` reaches verifies a SIGNATURE at all: one of the
/// credentials it VENDS is an AWS access key, which is what a SigV4 signature is verified
/// against.
///
/// `false` for an emulator that vends none — one serving with request authentication off, where
/// every credential is accepted as presented and no signature is checked anywhere. `None` is a
/// caller holding no handle onto any emulator, where the process-wide switch is all that is
/// left to ask.
fn verifies_signatures(served_through: Option<&EmbeddedEmulator>) -> bool {
    match served_through {
        Some(served_through) => served_through
            .credentials()
            .iter()
            .any(|credential| matches!(credential, VendedCredentials::AwsAccessKey { .. })),
        None => ::emulator_server::request_authentication::authentication_enabled(),
    }
}

/// The verification itself: the emulator's own authenticator, over the request as it arrived
/// and against the credentials the emulator serving it holds.
fn verified(
    req: &::http::Request<Vec<u8>>,
    signing_name: &'static str,
    served_through: &EmbeddedEmulator,
) -> bool {
    // The authenticator the router itself is built with, so one credential is verified against
    // one set of keys however it arrives. A process that registered none verifies nothing,
    // which is a request this surface reads as carrying no credential.
    let Some(authenticator) = SigV4Authenticator::minted_credentials() else {
        return false;
    };
    let Some(parts) = signed_parts(req) else {
        return false;
    };
    // The credential store of the emulator serving this request, reached through the
    // framework's own context constructor over the handle this surface holds (see the module
    // docs): the store itself is vended by an operation context, and a request on a domain's
    // own listener has none of its own.
    let identity = ServiceIdentity::new(SERVICE_SHAPE_ID, signing_name);
    let ctx = OperationContext::new(&parts, &identity, served_through.clone());
    authenticator
        .verify(&parts, req.body(), signing_name, ctx.credential_store())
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

    /// A handle onto an emulator whose request authentication is `enabled`, which is what
    /// decides whether this surface verifies a signature at all.
    fn served_through(enabled: bool) -> EmbeddedEmulator {
        let mut router = ::smithy_server_runtime::MultiServiceRouter::new();
        router.set_request_authentication(enabled);
        EmbeddedEmulator::from_router(router)
    }

    /// RULE: with nothing verifying a signature in the emulator serving the request, the
    /// credential a request presents is read by the scheme it presents — the front door's own
    /// reading — and a request presenting none presents none.
    #[test]
    fn a_request_is_read_as_the_front_door_reads_it() {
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
        let callback = served_through(false);
        for (case, authorization, expected) in rows {
            let answered =
                presents_verified_sigv4(&presented(authorization), "es", Some(&callback));
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected}, got {answered}"
            );
        }
    }

    /// RULE: where the emulator serving the request DOES verify signatures, a credential that
    /// does not verify is read as no credential at all — the fail-closed direction, which is
    /// what keeps a caller the front door would refuse from being promoted to the principal its
    /// access key id names.
    #[test]
    fn a_credential_that_does_not_verify_is_read_as_none() {
        // An emulator that verifies signatures, so the rows below are refused by the SIGNATURE
        // CHECK rather than by one that checks nothing at all.
        let callback = served_through(true);
        let own_key = format!(
            "AWS4-HMAC-SHA256 Credential={}/20260101/us-east-1/es/aws4_request, \
             SignedHeaders=host, Signature=0",
            SigV4Authenticator::for_this_process().access_key_id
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
            let answered =
                presents_verified_sigv4(&presented(authorization), "es", Some(&callback));
            assert!(
                !answered,
                "case {case:?}: expected the request to be read as presenting no credential, \
                 got {answered}"
            );
        }
    }

    /// RULE: a caller that holds no handle onto the emulator serving the request can verify
    /// nothing, so it reports a presented credential as not presented wherever signatures are
    /// checked at all.
    #[test]
    fn a_caller_holding_no_handle_verifies_nothing() {
        let signed = Some(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
             SignedHeaders=host, Signature=0",
        );
        // This process leaves request authentication off, which is the one configuration a
        // handle-less caller can be served under without a check it cannot make.
        assert!(
            !::emulator_server::request_authentication::authentication_enabled(),
            "case \"the test process\": expected request authentication to be off, which is \
             what this row is about"
        );
        let answered = presents_verified_sigv4(&presented(signed), "es", None);
        assert!(
            answered,
            "case \"no handle, a process that checks no signature\": expected the credential to \
             be read as presented, got {answered}"
        );
    }
}
