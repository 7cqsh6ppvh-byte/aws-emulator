// SPDX-License-Identifier: CC0-1.0

//! WHAT a refused `AssumeRoleWithWebIdentity` reports is what the VERIFICATION could
//! establish about the token — never the account's inventory of identity providers.
//!
//! RULE: the exchange answers a token it will not federate with the class the verification
//! reached, and there are two of them here. A token whose issuer publishes no key set this
//! process can read is refused as a verification key that could not be RETRIEVED, because
//! nothing was decided about the token at all — and that is the answer whether or not the
//! account registered a provider for that issuer, since registering one does not make the
//! key readable. A token verification material WAS available for — this emulator's own
//! record of having issued it, or a key set it serves — that did not establish a trusted
//! issuance is refused as a token that could not be VALIDATED: a signature that does not
//! check out, and an issuance no registered provider vouches for, are the same answer to the
//! caller. Neither sentence names the issuer, the role or the token.
//!
//! So the account's providers decide WHETHER the exchange is served, and the registration is
//! still the thing a client acts on — the same token is federated once a provider is
//! registered for its issuer and refused again once that provider is deregistered — but the
//! refusal is worded for the verification, not for the registration.
//!
//! The rows span what the rule generalises over: where the verification material comes from
//! (this emulator's record of an issuance, a key set no process here holds), whether the
//! account resolves a provider for the issuer, how the issuer is spelled (a bare host, a host
//! with a port and a path, the one issuer every account resolves without registering
//! anything), and WHEN the provider resolves — never, now, or not any more because the
//! account deregistered it.
//!
//! The emulator, the provider registration, the federated role and the exchange are the
//! helpers the suites beside this one own (`sts_sessions`, `web_identity_verification`,
//! `web_identity_federation`), reused rather than written again, and so are the two fixtures
//! that put an issuance of this emulator in front of the exchange
//! (`emulator_issued_token_issuer_registration`'s `record_issuance` and `provider_name`):
//! the issuance is recorded in the shared registry the issuing service writes
//! (`service_common::web_identity_tokens`), which is how an Amazon EKS cluster's projected
//! service account token reaches this exchange.

use std::time::SystemTime;

use super::emulator_issued_token_issuer_registration::{
    provider_name, record_issuance, AUDIENCE,
};
use super::sts_sessions::{
    element, emulator_account, emulator_with_iam, member, now_secs, query, LONG_TERM_KEY,
};
use super::web_identity_federation::segment;
use super::web_identity_verification::{create_federated_role, exchange, register_provider};

/// IAM's SigV4 signing name and awsQuery API version, for the one call the helpers beside
/// this suite do not already make: deregistering a provider.
const IAM_SIGNING_NAME: &str = "iam";
const IAM_API_VERSION: &str = "2010-05-08";

/// The error every refusal below carries (`InvalidIdentityToken` / HTTP 400).
const INVALID_IDENTITY_TOKEN: &str = "InvalidIdentityToken";
const REFUSED_STATUS: u16 = 400;

/// How AWS words the refusal of a token verification material was read for that did not
/// establish a trusted issuance.
const UNVALIDATED_TOKEN_MESSAGE: &str =
    "The web identity token provided could not be validated. See the \
     AssumeRoleWithWebIdentity documentation for requirements.";

/// How AWS words the refusal of a token whose issuer's verification key could not be read at
/// all.
const UNVERIFIABLE_TOKEN_MESSAGE: &str =
    "Couldn't retrieve verification key from your identity provider, please reference \
     AssumeRoleWithWebIdentity documentation for requirements";

/// The issuer every Amazon Cognito identity pool's tokens name: the one provider an account
/// resolves without registering anything.
const COGNITO_ISSUER: &str = "https://cognito-identity.amazonaws.com";

/// Where the verification material for a row's token comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Material {
    /// This emulator's own record of having issued the token, which stands in place of a
    /// signature — the class an Amazon EKS cluster's projected service account token and an
    /// Amazon Cognito `GetOpenIdToken` issuance are in.
    Issuance,
    /// A signature nothing in this process holds a key for: the issuer publishes its key set
    /// at its own endpoint.
    UnreadableKeySet,
}

/// What the account's providers do for a row's issuer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registration {
    /// The account registers no provider for it.
    None,
    /// The account registers one before the exchange.
    Registered,
    /// The account registers one, exchanges, and then DEREGISTERS it — the leg the row
    /// asserts is the exchange AFTER the deregistration.
    Deregistered,
}

/// What a row expects of the exchange: a federated session, or the refusal message of the
/// class the verification reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    Federated,
    Refused(&'static str),
}

/// One row of the table.
struct Row {
    case: &'static str,
    issuer: &'static str,
    material: Material,
    registration: Registration,
    expected: Expected,
}

/// The rows, in the order they are driven. Each names its OWN issuer, so a registration one
/// row makes cannot resolve another row's issuer.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an issuance of this emulator whose issuer the account resolves",
            issuer: "https://127.0.0.1:9297/id/1111111111111111111111111111AAAA",
            material: Material::Issuance,
            registration: Registration::Registered,
            expected: Expected::Federated,
        },
        Row {
            case: "an issuance of this emulator the account resolves no provider for",
            issuer: "https://127.0.0.1:9297/id/2222222222222222222222222222BBBB",
            material: Material::Issuance,
            registration: Registration::None,
            expected: Expected::Refused(UNVALIDATED_TOKEN_MESSAGE),
        },
        Row {
            case: "an issuance whose provider the account registered and then deregistered",
            issuer: "https://127.0.0.1:9297/id/3333333333333333333333333333CCCC",
            material: Material::Issuance,
            registration: Registration::Deregistered,
            expected: Expected::Refused(UNVALIDATED_TOKEN_MESSAGE),
        },
        Row {
            case: "an issuance of a bare-host issuer the account resolves no provider for",
            issuer: "https://issuer.example.org",
            material: Material::Issuance,
            registration: Registration::None,
            expected: Expected::Refused(UNVALIDATED_TOKEN_MESSAGE),
        },
        Row {
            case: "an issuance of the one issuer every account resolves unregistered",
            issuer: COGNITO_ISSUER,
            material: Material::Issuance,
            registration: Registration::None,
            expected: Expected::Federated,
        },
        Row {
            case: "a signed token whose issuer publishes its key set outside this emulator",
            issuer: "https://keys.example.net/oidc",
            material: Material::UnreadableKeySet,
            registration: Registration::None,
            expected: Expected::Refused(UNVERIFIABLE_TOKEN_MESSAGE),
        },
        Row {
            case: "the same unreadable key set, with a provider registered for the issuer",
            issuer: "https://registered.example.net/oidc",
            material: Material::UnreadableKeySet,
            registration: Registration::Registered,
            expected: Expected::Refused(UNVERIFIABLE_TOKEN_MESSAGE),
        },
        Row {
            case: "an unreadable key set whose provider was deregistered again",
            issuer: "https://dropped.example.net/oidc",
            material: Material::UnreadableKeySet,
            registration: Registration::Deregistered,
            expected: Expected::Refused(UNVERIFIABLE_TOKEN_MESSAGE),
        },
    ]
}

/// A token of `issuer` in the compact JWS form, signed with bytes only that issuer's own key
/// could have produced — which is to say, with bytes nothing in this process can check.
fn externally_signed_token(issuer: &str) -> String {
    format!(
        "{}.{}.{}",
        segment(r#"{"alg":"RS256","typ":"JWT","kid":"an-external-key"}"#),
        segment(
            &::serde_json::json!({
                "iss": issuer,
                "aud": AUDIENCE,
                "sub": "an-external-identity",
                "exp": now_secs() + 3_600,
            })
            .to_string()
        ),
        segment("a-signature-only-that-issuer-can-check")
    )
}

/// Deregister the provider `provider_arn` through IAM's own operation.
///
/// `pub(crate)` beside the suite that drives the inventory back and forth over one token's
/// life (`web_identity_issuer_reregistration`), because a second copy of one wire call is a
/// second place it can drift.
pub(crate) async fn deregister_provider(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    provider_arn: &str,
) {
    let (status, body) = query(
        router,
        LONG_TERM_KEY,
        IAM_SIGNING_NAME,
        IAM_API_VERSION,
        "DeleteOpenIDConnectProvider",
        &[("OpenIDConnectProviderArn", provider_arn.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteOpenIDConnectProvider expected HTTP 200, got {status} {body}"
    );
}

#[tokio::test]
async fn a_refused_exchange_reports_the_verification_and_not_the_provider_inventory() {
    let (router, engine) = emulator_with_iam();
    let now = SystemTime::now();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            issuer,
            material,
            registration,
            expected,
        } = row;
        let token = match material {
            Material::Issuance => {
                let token = format!("an-issuance-of-this-emulator-{index}");
                record_issuance(
                    &engine,
                    &token,
                    issuer,
                    &format!("system:serviceaccount:default:identity-{index}"),
                    now,
                );
                token
            }
            Material::UnreadableKeySet => externally_signed_token(issuer),
        };
        let provider = provider_name(issuer);
        // The trust policy names the provider of the token's OWN issuer, in the ARN form an
        // account's registration gives it, so a refused row is refused for what the
        // verification reached rather than for a principal the policy does not name.
        let provider_arn = format!(
            "arn:aws:iam::{}:oidc-provider/{provider}",
            emulator_account()
        );
        let registered_arn = match registration {
            Registration::None => None,
            Registration::Registered | Registration::Deregistered => {
                Some(register_provider(&router, issuer, AUDIENCE).await)
            }
        };
        let role_name = format!("verification-{index}");
        let role_arn =
            create_federated_role(&router, &role_name, &provider_arn, provider, AUDIENCE).await;

        if registration == Registration::Deregistered {
            // The registered leg first, so the row shows the deregistration is what took the
            // exchange away rather than it never having been served.
            let (status, body) = exchange(&router, &role_arn, &token).await;
            let served = matches!(material, Material::Issuance);
            assert_eq!(
                status,
                if served { 200 } else { REFUSED_STATUS },
                "case {case:?}: with the provider registered expected HTTP {}, got {status} \
                 {body}",
                if served { 200 } else { REFUSED_STATUS }
            );
            deregister_provider(
                &router,
                case,
                registered_arn
                    .as_deref()
                    .expect("a deregistered row registered a provider first"),
            )
            .await;
        }

        let (status, body) = exchange(&router, &role_arn, &token).await;
        match expected {
            Expected::Federated => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the exchange served, got {status} {body}"
                );
                let reported = member(case, &body, "Provider");
                assert_eq!(
                    reported, provider,
                    "case {case:?}: expected the provider {provider:?}, got {reported:?}"
                );
            }
            Expected::Refused(message) => {
                assert_eq!(
                    status, REFUSED_STATUS,
                    "case {case:?}: expected the exchange refused {REFUSED_STATUS}, got \
                     {status} {body}"
                );
                assert_eq!(
                    element(&body, "Code").as_deref(),
                    Some(INVALID_IDENTITY_TOKEN),
                    "case {case:?}: expected the code {INVALID_IDENTITY_TOKEN}, got {body}"
                );
                assert_eq!(
                    element(&body, "Message").as_deref(),
                    Some(message),
                    "case {case:?}: expected the message {message:?}, got {body}"
                );
                // The sentence is fixed text: nothing of the token, the issuer or the role
                // appears in it, which is what a client matching on the class reads.
                let reported = member(case, &body, "Message");
                assert!(
                    !reported.contains(issuer) && !reported.contains(provider),
                    "case {case:?}: the refusal must name no issuer, got {reported:?}"
                );
            }
        }
    }
}
