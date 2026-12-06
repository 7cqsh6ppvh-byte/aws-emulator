// SPDX-License-Identifier: CC0-1.0

//! Whether the SigV4 credential an `AWS_IAM` route's caller presented AUTHENTICATES: the access
//! key id names a credential this emulator holds, and the signature was computed with that
//! credential's secret.
//!
//! `Route$AuthorizationType` gives `AWS_IAM` "for using AWS IAM permissions", and AWS takes two
//! decisions for such a request — it AUTHENTICATES the credential, and then AUTHORIZES
//! `execute-api:Invoke` for the principal that credential speaks for. The first of those is this
//! module's: a made-up access key id, and a real one signed with the wrong secret, are both
//! refused before the api's own records decide anything and before any integration runs, so a
//! caller holding no credential of this emulator cannot reach a route that AWS admits nobody to
//! unsigned. (The second is [`super::iam_invoke_authorization`]'s: a credential that
//! authenticated is then authorized for `execute-api:Invoke` on the route's own ARN, so an
//! authenticated but unprivileged principal is refused rather than served.)
//!
//! ## Why this plane authenticates its own requests
//!
//! Signature verification belongs to the emulator, not to a service, and for every MODELLED
//! operation it stays there: the front door verifies the credential against the signing name of
//! the service that claimed the request. An invoke of a deployed stage is not a modelled
//! operation and is not signed under this service's name — it is signed under
//! [`EXECUTE_API_SIGNING_NAME`], the service AWS publishes the invoke endpoint and the
//! `execute-api:Invoke` action under — so the front door cannot be pointed at it from here
//! (`crate::service`'s module docs state the whole rule). What is NOT written here is the
//! verification itself: it is the emulator's own [`SigV4Authenticator`], ASKED about this plane's
//! signing name and this emulator's own credential store, so an invoke is held to the same
//! canonical request, the same clock skew and the same chunk signatures every other request of
//! this process is, and no second reading of SigV4 exists in this crate. The sibling REST data
//! plane authenticates its own `AWS_IAM` methods through the same core authenticator.
//!
//! ## When it is asked at all
//!
//! Only where the emulator serving the request authenticates requests — read off the handle the
//! request's own context carries, through the tree's one reading of that question. An emulator
//! running with request authentication off checks no signature anywhere, and a stage of it must
//! not be the one surface that does, or a client signing with a key that emulator never published
//! would be refused by this plane alone.
//!
//! The handle is there for EVERY invoke of a stage this plane serves: the seam the router hands
//! no request context carries the one this service remembered
//! (`super::serving_over_the_remembered_transport`), which reaches this same emulator. So the
//! credential a request presents decides the same thing whichever seam answered it, and the
//! browser-set headers that decide which seam that is are no input of this question. A surface
//! the core hands a BYTE STREAM rather than a request served under a context — the socket a
//! WEBSOCKET api's data plane is served on — asks the same question through
//! [`credential_presented_to_a_socket`], which builds the context from the head it read off the
//! wire and the handle that socket was opened with, so a route that requires a credential
//! decides the same thing there too.
//!
//! Nothing here reads or writes this service's records, and nothing it reads reaches a response:
//! what a refusal tells the caller is the gateway's own sentence for a credential that did not
//! admit the call ([`super::forbidden`]), and the CLASS is written only to this emulator's log.

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::emulator_server::{RequestAuthenticator, SigV4Authenticator};
use ::smithy_server_runtime::OperationContext;

/// The signing name an invoke of a deployed stage is signed under: the `execute-api` service AWS
/// publishes the invoke endpoint and the `execute-api:Invoke` action under, which is NOT this
/// service's own (`apigateway`, the control plane's).
const EXECUTE_API_SIGNING_NAME: &str = crate::state::EXECUTE_API_LABEL;

/// The code the emulator's own authenticator refuses a signature that does not match with, read
/// back so the log names the class rather than the authenticator's own sentence.
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";

/// What the credential a request presented came to, for the route whose `AuthorizationType`
/// requires one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credential {
    /// The request presented none at all.
    Absent,
    /// It presented one this emulator accepts for this plane: either the signature verified
    /// against the credential's own secret, or this emulator verifies no signature anywhere.
    Authenticated,
    /// It presented one that did not authenticate. The class is for the record this emulator
    /// keeps of the refusal; the caller is told the gateway's own sentence and nothing else.
    Unauthenticated(&'static str),
}

/// The classes a presented credential is refused as, which are what a record of the refusal
/// names: a credential nothing here could verify at all, one the authenticator will not act on
/// (no secret for that access key id, a session token that does not belong to it, a signing
/// window that has passed, or a scope naming another service), and a signature that is not the
/// one that credential's secret produces over this request.
const UNVERIFIABLE: &str = "a credential this seam cannot verify";
const UNKNOWN_CREDENTIAL: &str = "a credential this emulator does not hold";
const SIGNATURE_MISMATCH: &str = "a signature that does not match";

/// The verdict on the credential `req` presents.
///
/// `serving` is the context the request is being served under, and `None` only where this
/// emulator has handed this service no handle onto itself at all: the seam that carries no
/// request of its own builds one from the transport this service remembered
/// (`super::serving_over_the_remembered_transport`), so a credential presented to it is
/// verified against the same credentials and the same store as one presented to a named
/// invoke. With no handle at all a credential cannot be verified and is REFUSED rather than
/// admitted — unless this process verifies no signature at all, where every credential is
/// accepted as presented.
pub(crate) fn credential(req: &RtRequest, serving: Option<&OperationContext<'_>>) -> Credential {
    if !super::carries_sigv4_credential(req) {
        return Credential::Absent;
    }
    let Some(ctx) = serving else {
        return credential_where_nothing_can_verify(None);
    };
    if !verifies_signatures(Some(ctx.callback())) {
        return Credential::Authenticated;
    }
    // Past the guard above this emulator DOES accept access keys, so the authenticator it accepts
    // them through has to be there: a credential nothing can verify is refused rather than served.
    let Some(authenticator) = SigV4Authenticator::minted_credentials() else {
        return Credential::Unauthenticated(UNVERIFIABLE);
    };
    // The verification reads the request as the front door would: its method, its URI and its
    // headers, beside the body the signature covers. A request this plane cannot re-present at all
    // carries no signature anything could verify.
    let Some(parts) = parts_of(req) else {
        return Credential::Unauthenticated(SIGNATURE_MISMATCH);
    };
    let body = req.body().bytes().unwrap_or_default();
    match authenticator.verify(
        &parts,
        body,
        EXECUTE_API_SIGNING_NAME,
        ctx.credential_store(),
    ) {
        Ok(()) => Credential::Authenticated,
        Err(refused) if refused.code == SIGNATURE_MISMATCH_CODE => {
            Credential::Unauthenticated(SIGNATURE_MISMATCH)
        }
        // Everything else the authenticator refuses is a credential it will not act on: it holds
        // no secret for that access key id, the session token presented does not belong to it,
        // the signing window has passed, or the scope names another service than the one an
        // invoke of a deployed stage is signed under.
        Err(_) => Credential::Unauthenticated(UNKNOWN_CREDENTIAL),
    }
}

/// The verdict a surface that can verify NO SIGNATURE owes the credential a caller presents to
/// it — the seam that carries no request context ([`credential`] with `None`), and a request
/// head no `http` type will rebuild ([`credential_presented_to_a_socket`]), where no
/// authenticator and no credential store is reachable.
///
/// What such a surface must NOT do is admit on the strength of a credential merely being
/// PRESENT, which checks nothing: the verdict therefore reads nothing of the request. It is
/// `Unauthenticated` wherever this emulator verifies signatures — a surface that cannot check
/// must not be the one that admits, so a route requiring a credential is refused there rather
/// than served to whoever reaches it — and `Authenticated` only on an emulator that verifies NO
/// signature anywhere, where there is no check for this surface to be the exception to.
///
/// ONE verdict for both such surfaces, through the one reading of whether a signature is
/// checked at all ([`verifies_signatures`]), so they cannot answer a caller differently.
pub(crate) fn credential_where_nothing_can_verify(
    served_through: Option<&::smithy_server_runtime::EmbeddedEmulator>,
) -> Credential {
    verdict_where_nothing_verifies(verifies_signatures(served_through))
}

/// [`credential_where_nothing_can_verify`] from the one fact it turns on, so both of its
/// branches are decidable without an emulator.
fn verdict_where_nothing_verifies(verifies_signatures: bool) -> Credential {
    if verifies_signatures {
        Credential::Unauthenticated(UNVERIFIABLE)
    } else {
        Credential::Authenticated
    }
}

/// Whether the emulator a request is served through verifies a SIGNATURE at all: one of the
/// credentials it VENDS is an AWS access key, which is what a SigV4 signature is verified
/// against.
///
/// Asked of the HANDLE onto that emulator wherever the surface has one — the request path's own
/// context, and the api's own socket, which the operation that opened it handed the same handle
/// — through the tree's one reading of that question
/// (`service_com_amazonaws_apigateway_backplanecontrolservice::state::accepts_access_keys`, whose
/// own module states the rule), which the sibling `execute-api` data plane asks of the same
/// handle. `None` is the ONE surface that carries no handle either (the seam with no request
/// context), where the process-wide switch that decides whether this emulator authenticates
/// requests at all is what is left to ask.
///
/// One function for every surface of these planes, so none of them can differ about whether a
/// signature is checked.
fn verifies_signatures(
    served_through: Option<&::smithy_server_runtime::EmbeddedEmulator>,
) -> bool {
    match served_through {
        Some(callback) => {
            ::service_com_amazonaws_apigateway_backplanecontrolservice::state::accepts_access_keys(
                callback,
            )
        }
        None => ::emulator_server::request_authentication::authentication_enabled(),
    }
}

/// The verdict on the credential a caller presented to a surface the core hands a BYTE STREAM:
/// the socket a WEBSOCKET api's data plane is served on, which reads one request head off the
/// wire itself (`crate::service::websocket::transport`).
///
/// Such a surface holds no request context, but it DOES hold a handle onto the emulator serving
/// it — the one the operation that opened the socket was given — and that handle is everything
/// the verification needs: the credentials this emulator accepts and the store it resolves them
/// in. So the context is built here from the head that was read and this service's own vended
/// identity, exactly as the HTTP plane's context-less seam builds one from the transport it
/// remembered (`super::serving_over_the_remembered_transport`), and the SAME [`credential`]
/// reading decides. A surface that can verify must not refuse a correctly signed caller: a route
/// whose `AuthorizationType` requires a credential would then admit nobody at all over that
/// address, however the caller signed.
///
/// `head` is the request as it arrived — the method, the request target as written, and every
/// header field, the `Host` among them, which is what the canonical request is re-signed over. A
/// handshake carries no body, so the payload the signature covers is empty. A head no `http` type
/// will rebuild carries no signature anything could verify, and takes the verdict a surface that
/// verifies nothing owes ([`credential_where_nothing_can_verify`]).
pub(crate) fn credential_presented_to_a_socket(
    head: &::http::request::Parts,
    identity: &::smithy_server_runtime::ServiceIdentity,
    served_through: &::smithy_server_runtime::EmbeddedEmulator,
) -> Credential {
    let Some(req) = presented_request(head) else {
        return credential_where_nothing_can_verify(Some(served_through));
    };
    let ctx = OperationContext::new(head, identity, served_through.clone());
    credential(&req, Some(&ctx))
}

/// `head` as the request this plane is handed one, with the empty body an opening handshake
/// carries — the shape [`credential`] reads a presented credential off.
///
/// `None` for a head the runtime-API request types will not build, which is a request whose
/// signature could not have been computed over it either.
fn presented_request(head: &::http::request::Parts) -> Option<RtRequest> {
    let mut builder = ::http::Request::builder()
        .method(head.method.clone())
        .uri(head.uri.clone());
    for (name, value) in head.headers.iter() {
        builder = builder.header(name, value);
    }
    let built = builder
        .body(::aws_smithy_types::body::SdkBody::empty())
        .ok()?;
    RtRequest::try_from(built).ok()
}

/// The access key id a request PRESENTS, or `None` when it presents no SigV4 credential at
/// all.
///
/// Both places one travels, the pair [`super::carries_sigv4_credential`] reads for presence:
/// the `Credential=<akid>/<scope>` of the `Authorization` field an SDK signs with, read by the
/// core's own reading of that field (`::engine::extract_akid`), and the `X-Amz-Credential`
/// query parameter of a presigned URL, whose value is percent-encoded as a query parameter's
/// is.
///
/// It names WHO signed, which is a different question from whether the signature verifies
/// ([`credential`]): the key id alone admits nothing.
pub(crate) fn presented_access_key_id(parts: &::http::request::Parts) -> Option<String> {
    if parts
        .headers
        .get(::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("Credential="))
    {
        return Some(::engine::extract_akid(&parts.headers));
    }
    parts
        .uri
        .query()
        .unwrap_or_default()
        .split('&')
        .filter_map(|pair| pair.strip_prefix("X-Amz-Credential="))
        .filter_map(|credential| {
            ::percent_encoding::percent_decode_str(credential)
                .decode_utf8()
                .ok()
        })
        .filter_map(|credential| {
            credential
                .split('/')
                .next()
                .filter(|akid| !akid.is_empty())
                .map(str::to_string)
        })
        .next()
}

/// WHO the credential a request presented speaks for: the principal the access key id in it
/// names, resolved in the stores that hold the sessions and the long-term keys of this account
/// (`crate::service::authorization::PrincipalStores`, the one reading of that question in this
/// crate).
///
/// `None` for a request presenting no credential at all, for one whose session credential has
/// expired — a credential that speaks for nobody — and wherever no credential store is
/// reachable to resolve the key id in.
///
/// It is asked only of a credential that AUTHENTICATED ([`Credential::Authenticated`]): the
/// principal a request is reported as is the one whose secret signed it, so a key id anybody
/// could write into a field names nobody here.
///
/// Its one caller is [`caller_identity`], which is what the surfaces that REPORT a caller ask;
/// the principal alone is kept separate because what an event reports about a caller is more
/// than the principal.
fn presented_principal(
    parts: &::http::request::Parts,
    stores: &crate::service::authorization::PrincipalStores,
    credential_store: Option<&::emulator_server::CredentialStore>,
) -> Option<::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state::Identity> {
    let access_key_id = presented_access_key_id(parts)?;
    stores.identity(&access_key_id, credential_store?)
}

/// WHO the credential a request presented speaks for, as an event reports the verified caller
/// ([`super::proxy_event::CallerIdentity`]): the principal the access key id names, resolved
/// through [`presented_principal`], beside the key id itself.
///
/// `None` for a request presenting no credential at all, for one whose credential resolved no
/// principal of this emulator, and wherever no credential store is reachable to resolve the
/// key id in.
///
/// The ONE reading of that question in this crate, so one credential names one caller
/// whichever surface asked: the `AWS_IAM` route of the HTTP plane
/// (`super::authorization`), the WEBSOCKET opening handshake served under a request context
/// (`crate::service::websocket`), and the same handshake read off this api's own socket
/// (`crate::service::websocket::transport`). Asked only of a credential that AUTHENTICATED:
/// the caller a call is attributed to is the one whose secret signed it, so a key id anybody
/// could write into a field names nobody here.
pub(crate) fn caller_identity(
    parts: &::http::request::Parts,
    stores: &crate::service::authorization::PrincipalStores,
    credential_store: Option<&::emulator_server::CredentialStore>,
) -> Option<super::proxy_event::CallerIdentity> {
    let access_key = presented_access_key_id(parts)?;
    let resolved = presented_principal(parts, stores, credential_store)?;
    Some(super::proxy_event::CallerIdentity {
        user_arn: resolved.arn,
        account_id: resolved.account,
        principal_id: resolved.user_id,
        access_key,
    })
}

/// `req` as the request parts the emulator's own authenticator reads: the method, the URI and
/// every header, in the shapes `http` names them.
///
/// `None` when the request cannot be re-presented — a method, a URI or a header value the `http`
/// types refuse — which is a request no signature could have been computed over either.
pub(crate) fn parts_of(req: &RtRequest) -> Option<::http::request::Parts> {
    let mut builder = ::http::Request::builder()
        .method(req.method())
        .uri(req.uri());
    for (name, value) in req.headers().iter() {
        builder = builder.header(name, value);
    }
    Some(builder.body(()).ok()?.into_parts().0)
}

#[cfg(test)]
mod tests {
    //! The pure rules this module owns: a request that presents NO credential is told apart from
    //! one that presents a credential to verify, the classes a refusal is recorded as are
    //! distinct, and the verdict a surface that can verify no signature owes. That an `AWS_IAM`
    //! route serves a correctly signed invoke and refuses a forged one is pinned end to end,
    //! against an emulator whose authentication is ON, in
    //! `core/router/tests/all/apigatewayv2_iam_route_verifies_its_callers_signature.rs`.

    use super::*;

    /// RULE: a surface that can verify no signature REFUSES the credential a caller presents
    /// wherever this emulator verifies signatures — it cannot tell a real one from a forged one,
    /// and a surface that cannot check must not be the one that admits — and accepts one only
    /// where no signature is verified anywhere, where it would be the only surface checking.
    ///
    /// Both branches are driven here rather than through an emulator, because what decides them
    /// is one fact about the emulator and not anything in the request.
    #[test]
    fn a_surface_that_verifies_nothing_refuses_wherever_signatures_are_checked() {
        let cases: &[(&str, bool, Credential)] = &[
            (
                "an emulator that verifies signatures",
                true,
                Credential::Unauthenticated(UNVERIFIABLE),
            ),
            (
                "an emulator that verifies none",
                false,
                Credential::Authenticated,
            ),
        ];
        for (case, verifies, expected) in cases {
            let verdict = verdict_where_nothing_verifies(*verifies);
            assert_eq!(
                verdict, *expected,
                "case {case:?}: expected {expected:?}, got {verdict:?}"
            );
        }
    }

    /// A request carrying `headers`, as this plane is handed one.
    fn request(headers: &[(&str, &str)], query: &str) -> RtRequest {
        let mut builder = ::http::Request::builder()
            .method("GET")
            .uri(format!("https://abc1230000.execute-api.us-east-1.amazonaws.com/live/x{query}"));
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let built = builder
            .body(::aws_smithy_types::body::SdkBody::empty())
            .expect("a well-formed request");
        RtRequest::try_from(built).expect("a runtime-api request")
    }

    /// One row: what the request carries, and whether that is a credential PRESENTED.
    struct Presents {
        case: &'static str,
        headers: &'static [(&'static str, &'static str)],
        query: &'static str,
        presents: bool,
    }

    /// RULE: a request that presents no SigV4 credential is `Absent`, whatever else it carries,
    /// and one that presents a credential is not — the two are a different refusal class to the
    /// route that requires one.
    #[test]
    fn a_request_presenting_no_credential_is_told_from_one_presenting_a_credential() {
        // The rows span the ways a credential travels (the header, the presigned query) against
        // the requests that carry none (nothing at all, another authorization scheme, a query
        // parameter that merely begins like the presigned one).
        let cases = &[
            Presents {
                case: "no credential at all",
                headers: &[],
                query: "",
                presents: false,
            },
            Presents {
                case: "a bearer token",
                headers: &[("authorization", "Bearer abc.def.ghi")],
                query: "",
                presents: false,
            },
            Presents {
                case: "another query parameter",
                headers: &[],
                query: "?X-Amz-Credentials=1",
                presents: false,
            },
            Presents {
                case: "signed in the authorization header",
                headers: &[(
                    "authorization",
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/us-east-1/execute-api\
                     /aws4_request, SignedHeaders=host, Signature=00",
                )],
                query: "",
                presents: true,
            },
            Presents {
                case: "signed as a presigned URL",
                headers: &[],
                query: "?X-Amz-Credential=AKIDEXAMPLE%2F20261021%2Fus-east-1%2Fexecute-api\
                         %2Faws4_request",
                presents: true,
            },
        ];
        for row in cases {
            let req = request(row.headers, row.query);
            let verdict = credential(&req, None);
            assert_eq!(
                verdict == Credential::Absent,
                !row.presents,
                "case {:?}: expected presents={}, got {verdict:?}",
                row.case,
                row.presents
            );
        }
    }

    /// RULE: each refusal class is its own, so a record of a refused invoke names which one it
    /// was rather than collapsing them.
    #[test]
    fn each_refusal_class_is_distinct() {
        let classes = [UNVERIFIABLE, UNKNOWN_CREDENTIAL, SIGNATURE_MISMATCH];
        for (at, class) in classes.iter().enumerate() {
            assert!(
                !class.is_empty(),
                "case {class:?}: a class names what was refused"
            );
            for other in &classes[at + 1..] {
                assert_ne!(
                    class, other,
                    "case {class:?}: expected a class of its own, got the same text as {other:?}"
                );
            }
        }
    }
}
