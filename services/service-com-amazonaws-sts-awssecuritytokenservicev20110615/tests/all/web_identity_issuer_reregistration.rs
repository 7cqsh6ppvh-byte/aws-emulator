// SPDX-License-Identifier: CC0-1.0

//! Every `AssumeRoleWithWebIdentity` is decided on the account's identity providers AS THEY
//! STAND AT THAT CALL, and the refusal of a token no provider resolves says nothing about
//! that inventory.
//!
//! RULE: the exchange reads the account's provider records afresh on each call, so one and
//! the same token is federated while the account resolves an identity provider for the
//! issuer it names, refused `InvalidIdentityToken` / HTTP 400 with the fixed sentence AWS
//! words for a token the exchange could not validate while the account resolves none, and
//! federated again once a provider for that issuer is registered anew — the refusal carries
//! the same code and the same sentence whether the account never registered a provider or
//! registered and then deregistered one, because what a refusal reports is what the
//! verification established about the TOKEN and never the account's inventory.
//!
//! The leg the suites beside this one do not reach is the inventory coming BACK: they drive a
//! registration, or a registration and a deregistration, and stop there
//! (`web_identity_refusal_names_the_verification`, `emulator_issued_token_issuer_registration`).
//! A decision cached from the first call, or a token marked refused when its provider went
//! away, would still pass those and fail here.
//!
//! The rows differ along what the rule generalises over: the form of the issuer (a host with
//! a port and a path, as an Amazon EKS cluster announces one; a bare host; a host under a
//! path of several segments), how the account spells the URL when it registers the provider
//! again (exactly as the token's `iss` reads, or with a trailing slash the token does not
//! carry), and how many times the inventory alternates. The role and its trust policy are
//! written ONCE per row and never touched again, so each leg turns only on the provider
//! record.
//!
//! The emulator, the issuance fixture, the provider registration, the role and the exchange
//! are the helpers the suites beside this one own, reused rather than written again: the
//! issuance is recorded in the shared registry the issuing service writes
//! (`service_common::web_identity_tokens`), which is how an Amazon EKS cluster's projected
//! service account token reaches this exchange, and the provider and the role are written
//! through IAM's own operations.

use std::time::SystemTime;

use super::emulator_issued_token_issuer_registration::{provider_name, record_issuance, AUDIENCE};
use super::sts_sessions::{element, emulator_account, emulator_with_iam, member};
use super::web_identity_refusal_names_the_verification::deregister_provider;
use super::web_identity_verification::{create_federated_role, exchange, register_provider};

/// The error every refusal below carries (`InvalidIdentityToken` / HTTP 400).
const INVALID_IDENTITY_TOKEN: &str = "InvalidIdentityToken";
const REFUSED_STATUS: u16 = 400;

/// How AWS words the refusal of a token the exchange could not validate as a trusted
/// issuance — which is what an issuance the account resolves no provider for is. Fixed text
/// in its entirety: the sentence names neither the token, nor the issuer, nor the role.
const UNVALIDATED_TOKEN_MESSAGE: &str = "The web identity token provided could not be \
     validated. See the AssumeRoleWithWebIdentity documentation for requirements.";

/// One row: the issuer the issuance names, and the URL the account registers a provider for
/// on each pass — one registration per entry, each followed by a deregistration.
struct Row {
    case: &'static str,
    issuer: &'static str,
    registrations: &'static [&'static str],
}

/// An issuer of the form an Amazon EKS cluster announces: a host with a port, under a path
/// ending in the cluster's own identifier.
const PORT_AND_PATH_ISSUER: &str = "https://127.0.0.1:9297/id/5555555555555555555555555555EEEE";

/// An issuer spelled as a bare host, which is the form a third-party provider is usually
/// registered under.
const BARE_HOST_ISSUER: &str = "https://returning.example.org";

/// The same bare host spelled with the trailing slash a URL may carry and a token's `iss`
/// does not: the provider is still known by the host and path alone.
const BARE_HOST_ISSUER_SLASHED: &str = "https://returning.example.org/";

/// An issuer under a path of SEVERAL segments, so the join is not about a one-segment path.
const MULTI_SEGMENT_ISSUER: &str =
    "https://127.0.0.1:9297/clusters/eu-west-1/id/6666666666666666666666666666FFFF";

/// The rows, in the order they are driven. Each names its OWN issuer, so a registration one
/// row makes cannot resolve another row's issuer.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a host with a port and a path, registered again as the token spells it",
            issuer: PORT_AND_PATH_ISSUER,
            registrations: &[PORT_AND_PATH_ISSUER, PORT_AND_PATH_ISSUER],
        },
        Row {
            case: "a bare host registered again with a trailing slash the token lacks",
            issuer: BARE_HOST_ISSUER,
            registrations: &[BARE_HOST_ISSUER, BARE_HOST_ISSUER_SLASHED],
        },
        Row {
            case: "a host under a path of several segments, through one alternation",
            issuer: MULTI_SEGMENT_ISSUER,
            registrations: &[MULTI_SEGMENT_ISSUER],
        },
    ]
}

#[tokio::test]
async fn an_issuance_is_federated_again_once_its_issuer_is_registered_anew() {
    let (router, engine) = emulator_with_iam();
    let now = SystemTime::now();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            issuer,
            registrations,
        } = row;
        let token = format!("an-issuance-of-this-emulator-{index}");
        let subject = format!("system:serviceaccount:default:identity-{index}");
        record_issuance(&engine, &token, issuer, &subject, now);
        let provider = provider_name(issuer);
        // The trust policy names the provider of the token's OWN issuer, in the ARN form an
        // account's registration gives it, and is written once: every leg below turns on the
        // provider record alone.
        let provider_arn = format!(
            "arn:aws:iam::{}:oidc-provider/{provider}",
            emulator_account()
        );
        let role_name = format!("returning-issuance-{index}");
        let role_arn =
            create_federated_role(&router, &role_name, &provider_arn, provider, AUDIENCE).await;

        // Before the account registers anything: the issuance resolves to no provider, so the
        // exchange could not validate it.
        let before = refusal(&router, &role_arn, &token, case, "before any registration").await;
        assert!(
            !before.contains(issuer) && !before.contains(provider) && !before.contains(&token),
            "case {case:?}: the refusal must name neither the issuer nor the token, got \
             {before:?}"
        );

        for (pass, registered_url) in registrations.iter().enumerate() {
            let registered_arn = register_provider(&router, registered_url, AUDIENCE).await;
            // The provider is known by the issuer's host and path, which is the identifier the
            // trust policy already names — a trailing slash the registration URL carries is
            // not part of it, so the policy is not rewritten for a differently spelled
            // registration.
            assert_eq!(
                registered_arn.trim_end_matches('/'),
                provider_arn,
                "case {case:?} pass {pass}: registering {registered_url:?} must give the \
                 provider the trust policy already names, got {registered_arn:?}"
            );

            // With a provider for the issuer, the SAME token is federated — the first pass
            // and every pass after it.
            let (status, body) = exchange(&router, &role_arn, &token).await;
            assert_eq!(
                status, 200,
                "case {case:?} pass {pass}: expected the exchange served once {registered_url:?} \
                 is registered, got {status} {body}"
            );
            let reported = member(case, &body, "Provider");
            assert_eq!(
                reported, provider,
                "case {case:?} pass {pass}: expected the provider {provider:?}, got {reported:?}"
            );
            let reported = member(case, &body, "SubjectFromWebIdentityToken");
            assert_eq!(
                reported, subject,
                "case {case:?} pass {pass}: expected the subject {subject:?}, got {reported:?}"
            );

            // And once the account deregisters it again, the same token is refused exactly as
            // it was before any registration: the same code and the same sentence.
            deregister_provider(&router, case, &registered_arn).await;
            let after = refusal(
                &router,
                &role_arn,
                &token,
                case,
                "after the deregistration",
            )
            .await;
            assert_eq!(
                after, before,
                "case {case:?} pass {pass}: the refusal after a deregistration must read as the \
                 one before any registration ({before:?}), got {after:?}"
            );
        }
    }
}

/// One exchange that must be refused as a token this exchange could not validate, answering
/// the refusal MESSAGE so a caller can compare two refusals.
///
/// `leg` names which call of the row this is, so a failure says which leg diverged.
async fn refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    role_arn: &str,
    token: &str,
    case: &str,
    leg: &str,
) -> String {
    let (status, body) = exchange(router, role_arn, token).await;
    assert_eq!(
        status, REFUSED_STATUS,
        "case {case:?} {leg}: expected the exchange refused {REFUSED_STATUS}, got {status} {body}"
    );
    assert_eq!(
        element(&body, "Code").as_deref(),
        Some(INVALID_IDENTITY_TOKEN),
        "case {case:?} {leg}: expected the code {INVALID_IDENTITY_TOKEN}, got {body}"
    );
    assert_eq!(
        element(&body, "Message").as_deref(),
        Some(UNVALIDATED_TOKEN_MESSAGE),
        "case {case:?} {leg}: expected the message {UNVALIDATED_TOKEN_MESSAGE:?}, got {body}"
    );
    member(case, &body, "Message")
}
