// SPDX-License-Identifier: CC0-1.0

//! WHICH authorization provider the material a data-plane call presents in its own
//! `authorization` field could have issued, read from the FORM that material takes.
//!
//! Both of this service's data planes authorize a call against the providers the API set up —
//! an Event API's `authProviders` ([`super::event_api::authorized`]) and a GraphQL API's
//! `authenticationType` with its `additionalAuthenticationProviders`
//! ([`super::graphql_api::authorized`]) — and for everything but `API_KEY` the material
//! travels in ONE field whose value names no provider. The form that value takes is what says
//! which providers could have issued it, and material no provider the API set up could have
//! issued authorizes nothing: "You are not authorized to make this call."
//!
//! Two forms, because the field carries two kinds of material:
//!
//! * a SigV4-family credential — read through the tree's ONE reading of that presentation
//!   (`service_common::sigv4_presentation::presenting_authorization`) — is what a client SIGNS
//!   a call with, which is the `AWS_IAM` mode's material and nothing else's;
//! * anything else is a TOKEN, which is the material of the two modes that decide one — the
//!   `AMAZON_COGNITO_USER_POOLS` and `OPENID_CONNECT` modes — and of a Lambda authorizer,
//!   whose "authorization token" is whatever the client sent.
//!
//! So this refuses the pairing rather than the value: a signed call on an API that set up no
//! `AWS_IAM` mode, and a token on an API that set up no mode that takes one.
//!
//! For a SIGNED call it goes further, because the credential a signed call names is the one
//! piece of material this process can decide for itself ([`vended_credential`]): the key its
//! credential scope names has to be one this emulator VENDED — a session Security Token
//! Service minted that has not closed, an Identity and Access Management user's access key, or
//! the credential this process publishes for itself — and a session the clock has already
//! closed authorizes nothing. A key this emulator vended none of is admitted only while the
//! emulator is not authenticating requests at all (`emulator_server::authentication_enabled`,
//! the one switch its front door reads): a socket of this service never refuses a caller that
//! front door would serve, and never admits one it would refuse for its key.
//!
//! What a token CLAIMS stays each mode's own decision, and so does the sentence its refusal
//! states — the pool a Cognito token must come from ([`super::graphql_api::user_pool`]), the
//! issuer an OpenID Connect token must name ([`super::graphql_api::open_id_connect`]), the
//! function a Lambda authorizer's token is handed to ([`super::graphql_api::authorizer`]) —
//! and the SIGNATURE itself is computed over the whole request by the one verifier this
//! process has, at that front door. So this is the FLOOR both planes refuse on, below each of
//! those decisions.

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::sigv4_presentation;

use super::graphql_api::authorizer::LAMBDA_AUTH_TYPE;
use super::graphql_api::caller::IAM_AUTH_TYPE;
use super::graphql_api::open_id_connect::OPEN_ID_CONNECT_AUTH_TYPE;
use super::graphql_api::user_pool::USER_POOL_AUTH_TYPE;

/// The `AuthenticationType` values the material `presented` could have been issued by, read
/// from its form.
///
/// Empty for a value that is no material at all, which authorizes nothing whatever the API
/// set up.
#[must_use]
pub fn provider_types_of(presented: &str) -> &'static [&'static str] {
    let presented = presented.trim();
    if presented.is_empty() {
        return &[];
    }
    if sigv4_presentation::presenting_authorization(Some(presented)).is_some() {
        return SIGNED_CALL_TYPES;
    }
    TOKEN_TYPES
}

/// Whether the material `presented` authorizes a call on one of this service's data-plane
/// sockets, over the providers `configured` says the API set up for that call.
///
/// `configured` is the plane's own reading of its API's configuration, so each plane keeps one
/// answer to "did this API set that provider up" while this file holds the one reading of what
/// the material is and of what a signed call's credential has to be.
#[must_use]
pub fn authorizes(
    engine: &::engine::InMemoryEngine,
    presented: &str,
    configured: impl Fn(&str) -> bool,
) -> bool {
    let could_be = provider_types_of(presented);
    if !could_be.iter().any(|auth_type| configured(auth_type)) {
        return false;
    }
    // A SIGNED call: the credential it names is decided here, because it is a credential this
    // emulator vends rather than a secret some issuer holds.
    if could_be == SIGNED_CALL_TYPES {
        return vended_credential(engine, presented);
    }
    true
}

/// Whether the credential the signed call `presented` names is one this emulator VENDED, and
/// one that still stands for a principal.
///
/// The key id is read out of the credential scope through the core's own reader of it
/// (`engine::extract_akid`), the reader its front door resolves a caller with, and then looked
/// up where this emulator holds the credentials it vends:
///
/// * a SESSION Security Token Service minted — admitted while the window it was minted for is
///   open, and refused once the clock has closed it, since such a credential stands for no
///   principal any longer;
/// * an Identity and Access Management user's access key;
/// * the credential this process publishes for itself
///   (`emulator_server::SigV4Authenticator`), which is what the emulator's own in-process
///   calls and an operator's client sign with.
///
/// A key none of those hold is admitted only while this emulator is not authenticating
/// requests at all: the switch is the front door's own
/// (`emulator_server::authentication_enabled`), so this socket takes the same decision about a
/// caller's credential that the door would — it neither refuses a caller the door serves nor
/// admits one the door refuses for its key.
fn vended_credential(engine: &::engine::InMemoryEngine, presented: &str) -> bool {
    let key_id = scoped_access_key_id(presented);
    if let Some(sessions) = sts_store::service_state(engine) {
        let store = sessions.lock();
        if let Some(session) = store.session(&key_id) {
            return !session.is_expired(::std::time::SystemTime::now());
        }
    }
    if let Some(entities) = iam_store::service_state(engine) {
        if entities.lock().access_keys.contains_key(&key_id) {
            return true;
        }
    }
    if ::emulator_server::SigV4Authenticator::minted_credentials()
        .is_some_and(|minted| minted.access_key_id == key_id)
    {
        return true;
    }
    !::emulator_server::authentication_enabled()
}

/// The access key id the signed call `presented` names in its credential scope, read through
/// the core's own reader of it — which answers its own fallback for a value naming no key, so
/// a scope with no credential in it resolves to nothing this emulator vended, exactly as an
/// unknown key does.
fn scoped_access_key_id(presented: &str) -> String {
    let mut headers = ::http::HeaderMap::new();
    let Ok(value) = ::http::HeaderValue::from_str(presented.trim()) else {
        return String::new();
    };
    headers.insert(::http::header::AUTHORIZATION, value);
    ::engine::extract_akid(&headers)
}

/// The mode a SIGNED call's credential could be of: the one mode whose material IS an AWS
/// signature.
const SIGNED_CALL_TYPES: &[&str] = &[IAM_AUTH_TYPE];

/// The modes a TOKEN could be of: the two that decide one themselves, and the authorizer that
/// is handed whatever the client sent.
const TOKEN_TYPES: &[&str] = &[
    USER_POOL_AUTH_TYPE,
    OPEN_ID_CONNECT_AUTH_TYPE,
    LAMBDA_AUTH_TYPE,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_of_the_material_says_which_providers_could_have_issued_it() {
        // The rows span the forms the one field carries: a signed call's credential in both
        // of the SigV4 family's spellings, an issuer's token bare and behind the `Bearer`
        // scheme, an opaque token, and the values that are no material at all.
        let signed = "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/us-east-1/appsync/\
                      aws4_request, SignedHeaders=host, Signature=0000";
        let signed_ecdsa = "AWS4-ECDSA-P256-SHA256 Credential=AKIAEMULATOR/20260101/appsync/\
                            aws4_request, SignedHeaders=host, Signature=0000";
        let cases: &[(&str, &str, &[&str])] = &[
            ("a signed call's credential", signed, SIGNED_CALL_TYPES),
            (
                "a signed call under the ECDSA scheme of the same family",
                signed_ecdsa,
                SIGNED_CALL_TYPES,
            ),
            (
                "an issuer's token",
                "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIn0.c2ln",
                TOKEN_TYPES,
            ),
            (
                "the same token behind the Bearer scheme",
                "Bearer eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJodHRwczovL2kifQ.c2ln",
                TOKEN_TYPES,
            ),
            (
                "an opaque token, which only an authorizer takes",
                "Bearer opaque-to-every-mode",
                TOKEN_TYPES,
            ),
            ("no material at all", "   ", &[]),
        ];
        for (case, presented, expected) in cases {
            let actual = provider_types_of(presented);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected the providers {expected:?}, got {actual:?}"
            );
        }
    }

    #[test]
    fn material_of_no_configured_provider_claims_nothing() {
        // The rows span the pairing the planes ask about: material of a provider the API set
        // up, material of one it did not, and an API that set up neither kind. The signed
        // rows present a credential this emulator vended none of, which is admitted only
        // while it is not authenticating requests — which is what these cases run under.
        let engine = ::engine::InMemoryEngine::new();
        let signed = "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/us-east-1/appsync/\
                      aws4_request, SignedHeaders=host, Signature=0000";
        let cases: &[(&str, &str, &[&str], bool)] = &[
            (
                "a signed call on an API that set up AWS_IAM",
                signed,
                &[IAM_AUTH_TYPE],
                true,
            ),
            (
                "a signed call on an API that set up only a token mode",
                signed,
                &[USER_POOL_AUTH_TYPE],
                false,
            ),
            (
                "a token on an API that set up a user pool",
                "Bearer opaque",
                &[USER_POOL_AUTH_TYPE],
                true,
            ),
            (
                "a token on an API that set up an authorizer",
                "opaque",
                &[LAMBDA_AUTH_TYPE],
                true,
            ),
            (
                "a token on an API that set up only AWS_IAM",
                "Bearer opaque-to-every-mode",
                &[IAM_AUTH_TYPE],
                false,
            ),
            (
                "any material on an API that set up nothing but the key provider",
                "opaque",
                &["API_KEY"],
                false,
            ),
        ];
        for (case, presented, configured, expected) in cases {
            let actual = authorizes(&engine, presented, |auth_type| {
                configured.contains(&auth_type)
            });
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected the material to be claimed {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn a_signed_call_is_admitted_only_for_a_credential_this_emulator_vended() {
        // The credential this emulator publishes for this process is one it VENDED, so a
        // signed call naming it authorizes however the front door's switch is set. (A key
        // this emulator vended nothing under is that switch's own case: the core's reader of
        // a credential scope answers its own fallback for a scope naming no key at all, so
        // the two are one case here, and the data-plane suites cover it with the switch off.)
        let engine = ::engine::InMemoryEngine::new();
        let minted = ::emulator_server::SigV4Authenticator::for_this_process();
        let presented = format!(
            "AWS4-HMAC-SHA256 Credential={}/20260101/us-east-1/appsync/aws4_request, \
             SignedHeaders=host, Signature=0000",
            minted.access_key_id
        );
        let actual = authorizes(&engine, &presented, |auth_type| auth_type == IAM_AUTH_TYPE);
        assert!(
            actual,
            "case \"the credential this process publishes\": expected {presented:?} to \
             authorize a signed call, got {actual}"
        );
    }
}
