// SPDX-License-Identifier: CC0-1.0

//! The AWS credential a request to a DOMAIN's REST data plane presents, and what that
//! credential COUNTS FOR — at either address the plane answers.
//!
//! The emulator's front door verifies a signed request before any service serves it: the
//! router asks its own authenticator for every request it NAMES AN OPERATION for, and a
//! request whose signature does not check out never reaches a handler. A domain publishes a
//! listener of its own ([`crate::state::domain_plane`]) and the core hands that socket's
//! requests straight to the handler — the core owns the socket and its TLS, and the handler
//! owns the credential — so that surface has to ask the SAME question itself. Without it, a
//! caller that merely writes the SigV4 scheme into an `Authorization` header would be read as
//! the principal the access key id in it names, which is a caller the front door refuses.
//!
//! So the reading this module performs for the published address is: ask the emulator's own
//! authenticator ([`SigV4Authenticator`], the very one the router is built with) to verify the
//! request — over the method, the URI, the headers and the body as they arrived, against the
//! CREDENTIALS THAT EMULATOR HOLDS — and answer with what the credential counts for
//! ([`presented`]). The front door's own reading is [`presented_at_front_door`]: there the
//! ROUTER has already asked that same authenticator, for a request it named an operation for,
//! so what this module answers is whether this request is one of those.
//!
//! Three answers, because a request that presents credential material and a request that
//! presents none are in different positions, and the two are answered differently. The enum
//! that carries them is PRIVATE and [`Presented`] is opaque, so neither reading's caller can
//! declare a credential accepted — the presence of a scheme in a header is not a verification:
//!
//! * NONE — no AWS credential material at all. Such a request speaks for nobody, and the
//!   CLUSTER is what decides it: on a domain behind fine-grained access control it is the
//!   request the security plugin authenticates nobody for.
//! * VERIFIED ([`Presented::admitted`]) — credential material this emulator accepted, here or
//!   at the front door. The principal its access key id names is who the request speaks for,
//!   and both authorization decisions are taken for that principal.
//! * REFUSED ([`Presented::refusal`]) — credential material this emulator does NOT accept: an
//!   access key id it never minted, a signature that credential's secret did not produce, a
//!   session token that is not that credential's own, or a credential nothing in the path it
//!   arrived by verified at all. It is never promoted to the principal its key id names — the
//!   fail-closed direction — and it is not read as presenting nothing either: the layer that
//!   owns credentials refuses it, with the refusal this emulator's own front door answers that
//!   same credential with ([`Denied`]).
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
//! nothing, so where signatures are checked at all it refuses the credential — the fail-closed
//! direction, which is what keeps a caller the front door would refuse from being promoted to
//! the principal its access key id names.

use ::emulator_server::request_authentication::ACCESS_DENIED;
use ::emulator_server::{Denied, RequestAuthenticator, SigV4Authenticator, VendedCredentials};
use ::service_common::authentication_refusal::StatedAuthenticationRefusal;
use ::service_common::sigv4_presentation::PresentedCredential;
use ::smithy_server_runtime::{EmbeddedEmulator, OperationContext, Refused, ServiceIdentity};

/// This service's own identity, as its model publishes it (`smithy_query(query="service_info")`:
/// the service shape and its `sigv4Name`). It names the context this module builds to reach the
/// credentials the emulator serving the request holds; nothing of it travels on the wire.
const SERVICE_SHAPE_ID: &str = "com.amazonaws.opensearch#AmazonOpenSearchService";

/// The error classes THIS service names an authentication failure by, which is what the shared
/// statement of that rule restates the authentication layer's own verdict into
/// (`service_common::authentication_refusal`): a credential that resolves to nothing — an
/// access key id this emulator never minted, or a security token that is not the one issued for
/// the credential presenting it — is the unknown-credential class an SDK re-resolves its
/// credential chain on, and a signature that does not verify under a credential that DID
/// resolve names the secret half of the pair instead.
///
/// `missing_credential` is `None` because this plane does not word that class: a request that
/// presents no credential material at all is the CLUSTER's to decide, and on a domain behind
/// fine-grained access control the security plugin answers it `401` ([`super::unauthorized`]).
const STATED_REFUSAL: StatedAuthenticationRefusal = StatedAuthenticationRefusal {
    unresolved_credential: "InvalidClientTokenId",
    signature_mismatch: "SignatureDoesNotMatch",
    missing_credential: None,
};

/// What the AWS credential a request to a domain's REST plane counts for: see the module docs.
///
/// OPAQUE, and the enum it wraps is private, so a value of it is only ever produced by one of
/// the two readings this module owns — [`presented`] for the address a domain publishes, where
/// the signature is verified HERE, and [`presented_at_front_door`] for the service's front
/// door, where the ROUTER is what verified it. No caller can declare a credential accepted:
/// the presence of a scheme in an `Authorization` header is not a verification, and nothing
/// outside this module can turn one into [`Self::admitted`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Presented(Credential);

/// The three positions a request can be in about its AWS credential.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Credential {
    /// The request presents no AWS credential material at all.
    None,
    /// It presents credential material this emulator accepted.
    Verified,
    /// It presents credential material this emulator does not accept, carrying the class and
    /// the sentence AWS words that failure with.
    Refused(CredentialRefusal),
}

/// The refusal credential material this emulator does not accept earns: the error class a
/// client branches on and the sentence stating which rule turned it down.
///
/// The framework's own [`Refused`], as every other refusal of this emulator carries it, and
/// stated by the shared statement of that rule ([`refusal_of`]) rather than by this module: the
/// authentication layer's verdict is the layer's, and HOW a service words it is one rule the
/// tree states once.
pub(super) type CredentialRefusal = Refused;

/// How this plane words the verdict `denied` the emulator's own authenticator reached, for a
/// request that presented `presented`.
///
/// The classes and the sentences come from the tree's one statement of that rule
/// (`service_common::authentication_refusal`), so a credential refused here is worded as AWS
/// words it and as the front door of a service that wires the same statement words it: the
/// unknown-credential class with the sentence of the stage that resolved it — the key id's or
/// the security token's — and the signature class with SigV4's own signature sentence. The
/// layer's generic `AccessDenied` is deliberately never sent: it is an AUTHORIZATION denial,
/// and a client told that about a stale key diagnoses a policy problem and stops.
///
/// A verdict the statement does not restate keeps the layer's own code and sentence, which for
/// the one such verdict this verification can reach — a request signed too far from this clock,
/// `RequestTimeTooSkewed` — is already AWS's own class and wording for it.
fn refusal_of(denied: Denied, presented: PresentedCredential) -> CredentialRefusal {
    STATED_REFUSAL
        .restated(denied.code, presented)
        .or_else(|| STATED_REFUSAL.stated(denied.code, presented))
        .unwrap_or_else(|| Refused {
            code: denied.code.to_string(),
            message: denied.message.to_string(),
        })
}

impl Presented {
    /// Whether the request presents an AWS credential a principal is resolved from, which is
    /// what the decisions downstream are taken for.
    pub(super) fn admitted(&self) -> bool {
        matches!(self.0, Credential::Verified)
    }

    /// The refusal the credential earned, where this emulator does not accept it.
    pub(super) fn refusal(&self) -> Option<&CredentialRefusal> {
        match &self.0 {
            Credential::Refused(refusal) => Some(refusal),
            Credential::None | Credential::Verified => None,
        }
    }
}

/// What a request at the service's FRONT DOOR presents.
///
/// `router_verified` is whether the ROUTER authenticated this request. It verifies the
/// credential of every request it NAMES AN OPERATION for, against the very keys [`presented`]
/// verifies against, and this plane is named as one for a request carrying a SigV4 credential
/// ([`crate::service::EmulatedService::override_operation`]) — so such a request arrives here
/// already accepted. A request the router named no operation for reached this plane through the
/// routing-error seam, which the router consults BEFORE it authenticates anything: nothing
/// verified that credential, so it is refused rather than admitted on the strength of a
/// header's first sixteen bytes. The two are told apart by the one thing that differs between
/// them — the operation context the router builds for an operation and for nothing else.
pub(super) fn presented_at_front_door(
    authorization: Option<&str>,
    uri: &str,
    router_verified: bool,
) -> Presented {
    if !super::presents_sigv4(authorization, uri) {
        return Presented(Credential::None);
    }
    if router_verified {
        return Presented(Credential::Verified);
    }
    // Nothing resolved this credential, so there is no verdict about it to word beyond that:
    // the layer's unresolved-credential verdict, stated in the classes this plane names. What
    // the request presented is read by the shared reading over the two places SigV4 puts a
    // presentation — the header this is handed and the request's own query.
    let presented = PresentedCredential::of(authorization, None, query_of(uri));
    Presented(Credential::Refused(refusal_of(ACCESS_DENIED, presented)))
}

/// The raw query of `uri`, which is one of the two places SigV4 puts a presentation.
fn query_of(uri: &str) -> Option<&str> {
    uri.split_once('?').map(|(_, query)| query)
}

/// What `req`, which arrived on a domain's own listener, presents: see the module docs.
///
/// `signing_name` is the credential scope a client signs a request to this address with, which
/// is the one the address was published under ([`crate::state::domain_plane`]).
///
/// `served_through` is the handle onto the emulator serving the request — the one the listener
/// was opened with — and `None` only for a caller that holds none, which can verify nothing.
pub(super) fn presented(
    req: &::http::Request<Vec<u8>>,
    signing_name: &'static str,
    served_through: Option<&EmbeddedEmulator>,
) -> Presented {
    let presents = super::presents_sigv4(
        req.headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        &req.uri().to_string(),
    );
    if !presents {
        return Presented(Credential::None);
    }
    if !verifies_signatures(served_through) {
        return Presented(Credential::Verified);
    }
    // WHAT the request presented, read by the tree's one reading of that rule: which of the two
    // conditions the unknown-credential class carries depends on whether a security token
    // travelled with the credential ([`refusal_of`]).
    let presented = PresentedCredential::of(
        req.headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok()),
        req.headers()
            .get(::service_common::sigv4_presentation::SECURITY_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        req.uri().query(),
    );
    // Past this guard the emulator DOES check signatures, so a surface that cannot check one is
    // not the surface that admits: the credential is refused rather than resolved to the
    // principal its access key id names.
    let Some(served_through) = served_through else {
        return Presented(Credential::Refused(refusal_of(ACCESS_DENIED, presented)));
    };
    match verified(req, signing_name, served_through) {
        Ok(()) => Presented(Credential::Verified),
        Err(denied) => Presented(Credential::Refused(refusal_of(denied, presented))),
    }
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
/// and against the credentials the emulator serving it holds — and the refusal that
/// authenticator words where it does not accept the credential.
fn verified(
    req: &::http::Request<Vec<u8>>,
    signing_name: &'static str,
    served_through: &EmbeddedEmulator,
) -> Result<(), Denied> {
    // The authenticator the router itself is built with, so one credential is verified against
    // one set of keys however it arrives. A process that registered none can accept no
    // credential at all.
    let Some(authenticator) = SigV4Authenticator::minted_credentials() else {
        return Err(ACCESS_DENIED);
    };
    let Some(parts) = signed_parts(req) else {
        return Err(ACCESS_DENIED);
    };
    // The credential store of the emulator serving this request, reached through the
    // framework's own context constructor over the handle this surface holds (see the module
    // docs): the store itself is vended by an operation context, and a request on a domain's
    // own listener has none of its own.
    let identity = ServiceIdentity::new(SERVICE_SHAPE_ID, signing_name);
    let ctx = OperationContext::new(&parts, &identity, served_through.clone());
    authenticator.verify(&parts, req.body(), signing_name, ctx.credential_store())
}

/// The request AS IT ARRIVED, in the form the authenticator verifies: its method, its URI and
/// its headers, which are what a signature covers beside the body.
///
/// Rebuilt rather than cloned because the request is borrowed and `http::Request` is not
/// `Clone`; a request this rebuild cannot take apart is one no signature could be checked
/// over, and whose credential is therefore not one this emulator accepts.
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
    fn request_presenting(authorization: Option<&str>) -> ::http::Request<Vec<u8>> {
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
        // (the case, what it presents, whether the credential is admitted)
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
            let answered = presented(&request_presenting(authorization), "es", Some(&callback));
            assert_eq!(
                answered.admitted(),
                expected,
                "case {case:?}: expected admitted {expected}, got {answered:?}"
            );
            assert!(
                answered.refusal().is_none(),
                "case {case:?}: expected no refusal where nothing checks a signature, got \
                 {answered:?}"
            );
        }
    }

    /// RULE: at the service's FRONT DOOR a credential counts for something only where the
    /// ROUTER verified it, which it does for every request it names an operation for and for
    /// nothing else: credential material that reached the plane through the routing-error seam —
    /// which the router consults before it authenticates anything — is refused rather than
    /// admitted on the strength of the scheme it wrote, and a request presenting nothing
    /// presents nothing either way.
    #[test]
    fn the_front_door_admits_only_what_the_router_verified() {
        let signed = Some(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
             SignedHeaders=host, Signature=0",
        );
        // What one row states: what it presents, whether the router verified it, whether it is
        // admitted, and the error code the refusal carries.
        struct Row {
            case: &'static str,
            authorization: Option<&'static str>,
            router_verified: bool,
            admitted: bool,
            code: Option<&'static str>,
        }
        let rows: [Row; 4] = [
            Row {
                case: "a SigV4 credential on a request the router named an operation for",
                authorization: signed,
                router_verified: true,
                admitted: true,
                code: None,
            },
            Row {
                case: "a SigV4 credential on a request the router verified nothing for",
                authorization: signed,
                router_verified: false,
                admitted: false,
                code: Some("InvalidClientTokenId"),
            },
            Row {
                case: "no credential, and an operation named",
                authorization: None,
                router_verified: true,
                admitted: false,
                code: None,
            },
            Row {
                case: "no credential, and nothing verified",
                authorization: None,
                router_verified: false,
                admitted: false,
                code: None,
            },
        ];
        for row in rows {
            let answered = presented_at_front_door(
                row.authorization,
                "/catalogue/_search",
                row.router_verified,
            );
            assert_eq!(
                answered.admitted(),
                row.admitted,
                "case {:?}: expected admitted {}, got {answered:?}",
                row.case,
                row.admitted
            );
            let refused = answered.refusal().map(|refusal| refusal.code.as_str());
            assert_eq!(
                refused, row.code,
                "case {:?}: expected the refusal code {:?}, got {refused:?}",
                row.case, row.code
            );
        }
    }

    /// RULE: where the emulator serving the request DOES verify signatures, credential material
    /// it does not accept is REFUSED rather than resolved to the principal its access key id
    /// names — the fail-closed direction — and refused with the code that names which rule
    /// turned it down, while a request presenting no AWS credential material at all presents
    /// none.
    ///
    /// The rows here present credential FIELDS rather than real signatures; a real signature
    /// that the credential's own secret did not produce — and the
    /// `SignatureDoesNotMatch` it earns — is driven over this surface end to end by
    /// `tests/all/fgac_signed_requests_on_the_published_listener.rs`.
    #[test]
    fn a_credential_that_does_not_verify_is_refused() {
        // An emulator that verifies signatures, so the rows below are decided by the SIGNATURE
        // CHECK rather than by one that checks nothing at all.
        let callback = served_through(true);
        let own_key = format!(
            "AWS4-HMAC-SHA256 Credential={}/20260101/us-east-1/es/aws4_request, \
             SignedHeaders=host, Signature=0",
            SigV4Authenticator::for_this_process().access_key_id
        );
        // What one row states: what it presents, and the error class the refusal names with the
        // sentence it carries — `None` for a request that presents no AWS credential material
        // at all.
        struct Row {
            case: &'static str,
            authorization: Option<String>,
            stated: Option<(&'static str, &'static str)>,
        }
        let unresolved = Some((
            "InvalidClientTokenId",
            ::service_common::authentication_refusal::UNRESOLVED_CREDENTIAL_MESSAGE,
        ));
        let rows: [Row; 5] = [
            Row {
                case: "no Authorization header at all",
                authorization: None,
                stated: None,
            },
            Row {
                case: "a Basic credential",
                authorization: Some("Basic dXNlcjpwYXNz".to_string()),
                stated: None,
            },
            Row {
                case: "a SigV4 credential naming a key this emulator never minted",
                authorization: Some(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/es/aws4_request, \
                     SignedHeaders=host, Signature=0"
                        .to_string(),
                ),
                stated: unresolved,
            },
            Row {
                case: "a SigV4 credential naming another service's scope",
                authorization: Some(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
                     SignedHeaders=host, Signature=0"
                        .to_string(),
                ),
                stated: unresolved,
            },
            Row {
                case: "this emulator's OWN key id, in a header carrying no `x-amz-date` for a \
                       signature to be read against",
                authorization: Some(own_key),
                stated: unresolved,
            },
        ];
        for row in rows {
            let request = request_presenting(row.authorization.as_deref());
            let answered = presented(&request, "es", Some(&callback));
            assert!(
                !answered.admitted(),
                "case {:?}: expected the credential not to be admitted, got {answered:?}",
                row.case
            );
            let stated = answered
                .refusal()
                .map(|refusal| (refusal.code.as_str(), refusal.message.as_str()));
            assert_eq!(
                stated, row.stated,
                "case {:?}: expected the refusal {:?}, got {stated:?}",
                row.case, row.stated
            );
        }
    }

    /// RULE: a caller that holds no handle onto the emulator serving the request can verify
    /// nothing, so where signatures are checked at all it admits no presented credential, and
    /// where none are checked anywhere it reads one exactly as the front door reads it.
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
        let answered = presented(&request_presenting(signed), "es", None);
        assert!(
            answered.admitted(),
            "case \"no handle, a process that checks no signature\": expected the credential to \
             be read as presented, got {answered:?}"
        );
    }
}
