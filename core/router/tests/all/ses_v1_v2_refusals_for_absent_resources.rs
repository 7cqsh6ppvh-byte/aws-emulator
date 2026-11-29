// SPDX-License-Identifier: CC0-1.0

//! What the account's two email APIs REFUSE a call about a resource the account does not
//! hold with, and in whose words.
//!
//! Three rules, each about one refusal class the two surfaces answer differently on
//! purpose, and each asserted over a SET of inputs rather than one:
//!
//! 1. **A classic-surface write of a configuration set's own sending state names an
//!    update conflict, not a missing set.** Both `UpdateConfigurationSet…Enabled` toggles
//!    answer a name the account holds no set under with the retryable query code
//!    `Throttling` and the update-conflict sentence naming that set, where the READ of the
//!    same name (`DescribeConfigurationSet`) keeps the terminal not-found refusal and the
//!    v2 write of the same options answers its own `NotFoundException` — and none of them
//!    records the set.
//! 2. **A second recording of an email identity the ACCOUNT already holds is refused as
//!    one that exists**, whichever API started it: the v2 `CreateEmailIdentity` answers
//!    `AlreadyExistsException` naming the identity the request spelled, and the identity it
//!    refused stays exactly as it was, reported by both surfaces.
//! 3. **A sending-authorization policy call about an identity the account has not verified
//!    is refused as an invalid identity.** The classic surface answers `InvalidParameterValue`
//!    with one fixed sentence that names no value at all, stores nothing and removes
//!    nothing; the v2 counterpart answers its own `NotFoundException` quoting the identity;
//!    and the policy LISTING refuses nothing, reporting such an identity as carrying no
//!    policy.
//!
//! The rows differ along what the rules generalise over: the operation, the form of the
//! name (a configuration set under both admitted name characters; a mailbox, a dotted and
//! tagged mailbox, a subdomain mailbox, an apex domain, an identity ARN), the surface that
//! recorded the resource, and the surface the refusal is read on.
//!
//! The request harness is the sibling suite's
//! (`ses_account_sending_switch_shared_across_v1_and_v2.rs`): the same two surfaces over
//! the same assembly `core/router/src/lib.rs` performs, so there is one copy of it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, members_of, opt_element};
use crate::ses_account_sending_switch_shared_across_v1_and_v2::{
    router, v1, v1_ok, v2, v2_ok, REGION,
};

/// The query error code the classic surface answers a write of a configuration set's own
/// sending state with when the account holds no set under the requested name — the
/// RETRYABLE class, which is why it is not the not-found one the read path answers.
const UPDATE_CONFLICT_CODE: &str = "Throttling";

/// The fixed sentence the classic surface refuses a sending-authorization policy call for
/// an identity that is not a verified identity of the account with. It interpolates
/// nothing: the refusal never names the identity it was asked about.
const INVALID_POLICY_IDENTITY: &str =
    "Invalid identity. Must be a verified email address or domain.";

/// The update-conflict sentence, naming the set the request asked to update.
fn update_conflict(set: &str) -> String {
    format!("Update conflict when updating configuration set <{set}>.")
}

/// The sentence both surfaces state a configuration set the account holds none under in.
fn configuration_set_absent(set: &str) -> String {
    format!("Configuration set <{set}> does not exist.")
}

/// The sentence the v2 surface refuses a call about an email identity the account does not
/// hold with, on the operations of that identity's POLICY plane, which quote the name.
fn email_identity_absent(identity: &str) -> String {
    format!("Email identity <{identity}> does not exist.")
}

/// The sentence the v2 surface refuses a second recording of an identity the account
/// already holds with. AWS's wording ends in the ungrammatical `already exist.`
fn email_identity_present(identity: &str) -> String {
    format!("Email identity {identity} already exist.")
}

/// One sending-authorization policy naming `identity` as the resource it authorizes
/// sending through, written the way a client sends one: a statement with the `Principal`
/// it grants to.
fn policy(identity: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "Authorize",
            "Effect": "Allow",
            "Principal": {"AWS": "arn:aws:iam::000000000000:root"},
            "Action": "ses:SendEmail",
            "Resource": format!("arn:aws:ses:{REGION}:000000000000:identity/{identity}"),
        }],
    })
    .to_string()
}

/// Record `identity` as an identity of the account through the classic surface, by the
/// call of that surface which adds an identity of its class and nothing else.
async fn verify_identity(router: &MultiServiceRouter, case: &str, identity: &str) {
    if identity.contains('@') {
        v1_ok(
            router,
            case,
            "VerifyEmailIdentity",
            &[("EmailAddress", identity.to_string())],
        )
        .await;
    } else {
        v1_ok(
            router,
            case,
            "VerifyDomainIdentity",
            &[("Domain", identity.to_string())],
        )
        .await;
    }
}

/// The policy names the classic surface's `ListIdentityPolicies` reports for `identity`.
async fn policy_names(router: &MultiServiceRouter, case: &str, identity: &str) -> Vec<String> {
    let answered = v1_ok(
        router,
        case,
        "ListIdentityPolicies",
        &[("Identity", identity.to_string())],
    )
    .await;
    block_of(&answered, "PolicyNames")
        .map(|list| members_of(list).into_iter().map(str::to_string).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_v1_configuration_set_toggle_on_a_set_the_account_lacks_names_an_update_conflict() {
    let router = router();

    // The rows span both v1 toggles that write a set's own state, both settings each can
    // ask for, and names built from each character class a configuration-set name admits.
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "the sending switch, asked to pause",
            "UpdateConfigurationSetSendingEnabled",
            "ghost-sending-set",
            false,
        ),
        (
            "the sending switch, asked to resume",
            "UpdateConfigurationSetSendingEnabled",
            "GhostSending2",
            true,
        ),
        (
            "the reputation-metrics switch, asked to collect",
            "UpdateConfigurationSetReputationMetricsEnabled",
            "ghost_reputation_set",
            true,
        ),
        (
            "the reputation-metrics switch, asked to stop collecting",
            "UpdateConfigurationSetReputationMetricsEnabled",
            "ghost-reputation-2",
            false,
        ),
    ];

    for (case, action, set, enabled) in rows {
        let refused = v1(
            &router,
            case,
            action,
            &[
                ("ConfigurationSetName", (*set).to_string()),
                ("Enabled", enabled.to_string()),
            ],
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400 from {action}, got {} with {}",
            refused.status, refused.text
        );
        assert_eq!(
            (refused.code(), refused.message()),
            (UPDATE_CONFLICT_CODE.to_string(), update_conflict(set)),
            "case {case:?}: expected the update-conflict refusal, got {:?}",
            (refused.code(), refused.message())
        );

        // The READ of the same name keeps the terminal not-found refusal: the two
        // operations differ on purpose.
        let described = v1(
            &router,
            case,
            "DescribeConfigurationSet",
            &[("ConfigurationSetName", (*set).to_string())],
        )
        .await;
        assert_eq!(
            (
                described.status,
                described.code(),
                described.message()
            ),
            (
                400,
                "ConfigurationSetDoesNotExist".to_string(),
                configuration_set_absent(set)
            ),
            "case {case:?}: expected the describe refusal for the same name, got {} {:?}",
            described.status,
            (described.code(), described.message())
        );

        // The v2 write of the same options answers its OWN refusal for that name.
        let v2_refused = v2(
            &router,
            case,
            "PUT",
            &format!("/v2/email/configuration-sets/{set}/sending"),
            Some(json!({ "SendingEnabled": enabled })),
        )
        .await;
        assert_eq!(
            (v2_refused.status, v2_refused.code(), v2_refused.message()),
            (
                404,
                "NotFoundException".to_string(),
                configuration_set_absent(set)
            ),
            "case {case:?}: expected the v2 not-found refusal, got {} with {}",
            v2_refused.status,
            v2_refused.text
        );

        // None of those calls recorded the set: it is still absent from both surfaces.
        let listed = v1_ok(&router, case, "ListConfigurationSets", &[]).await;
        assert!(
            !listed.contains(set),
            "case {case:?}: no refusal may record the set, got {listed}"
        );
        let read = v2(
            &router,
            case,
            "GET",
            &format!("/v2/email/configuration-sets/{set}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: no refusal may record the set, got {} with {}",
            read.status, read.text
        );
    }
}

#[tokio::test]
async fn a_second_recording_of_an_identity_the_account_holds_is_refused_as_one_that_exists() {
    let router = router();

    // The rows span the forms an identity takes and which surface recorded it first: a
    // plain mailbox, a dotted-and-tagged mailbox, a mailbox under a subdomain and an apex
    // domain through the classic surface, and one recorded through the v2 surface itself.
    let rows: &[(&str, &str, bool)] = &[
        ("a mailbox the classic API is verifying", "shared@example.com", true),
        (
            "a dotted and tagged mailbox the classic API is verifying",
            "first.last+promo@example.com",
            true,
        ),
        (
            "a mailbox under a subdomain the classic API is verifying",
            "sender@mail.example.net",
            true,
        ),
        ("a domain the classic API is verifying", "example.org", true),
        ("an identity the v2 API recorded itself", "v2only@example.com", false),
    ];

    for (case, identity, recorded_on_v1) in rows {
        if *recorded_on_v1 {
            verify_identity(&router, case, identity).await;
        } else {
            v2_ok(
                &router,
                case,
                "POST",
                "/v2/email/identities",
                Some(json!({ "EmailIdentity": identity })),
            )
            .await;
        }

        // Twice, because the refusal is about the identity the account holds rather than
        // about the first call that was refused.
        for attempt in ["first", "second"] {
            let refused = v2(
                &router,
                case,
                "POST",
                "/v2/email/identities",
                Some(json!({ "EmailIdentity": identity })),
            )
            .await;
            assert_eq!(
                refused.status, 400,
                "case {case:?} ({attempt} attempt): expected HTTP 400, got {} with {}",
                refused.status, refused.text
            );
            assert_eq!(
                (refused.code(), refused.message()),
                (
                    "AlreadyExistsException".to_string(),
                    email_identity_present(identity)
                ),
                "case {case:?} ({attempt} attempt): expected the already-exists refusal, got \
                 {:?}",
                (refused.code(), refused.message())
            );
        }

        // The refused create left the identity the account holds exactly where it was:
        // both surfaces still report it, with a verification state of its own.
        let reported = v1_ok(
            &router,
            case,
            "GetIdentityVerificationAttributes",
            &[("Identities.member.1", (*identity).to_string())],
        )
        .await;
        assert!(
            reported.contains(identity) && opt_element(&reported, "VerificationStatus").is_some(),
            "case {case:?}: expected the classic API to still report the identity, got {reported}"
        );
        let read = v2(
            &router,
            case,
            "GET",
            &format!("/v2/email/identities/{identity}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected the v2 API to still report the identity, got {} with {}",
            read.status, read.text
        );
    }
}

#[tokio::test]
async fn a_policy_call_about_an_identity_the_account_has_not_verified_is_refused_as_invalid() {
    let router = router();
    // One verified identity carrying a policy, so a refusal below that leaked into the
    // store would be visible, and the positive control at the end is about the identity.
    let verified = "owner@example.com";
    verify_identity(&router, "the account's own identity", verified).await;
    v1_ok(
        &router,
        "the account's own identity",
        "PutIdentityPolicy",
        &[
            ("Identity", verified.to_string()),
            ("PolicyName", "Authorize".to_string()),
            ("Policy", policy(verified)),
        ],
    )
    .await;

    // The rows span the forms the `Identity` member documents — "its name or ... its
    // Amazon Resource Name" — over a mailbox, a domain and an ARN, none of them an
    // identity this account holds.
    let ghosts: &[(&str, &str)] = &[
        ("a mailbox nobody verified", "stranger@example.com"),
        ("a domain nobody verified", "not-verified.example"),
        (
            "an identity ARN nobody verified",
            "arn:aws:ses:us-east-1:000000000000:identity/stranger.example",
        ),
    ];

    for (case, ghost) in ghosts {
        // Both a policy name the verified identity carries and one nobody ever put: the
        // refusal is about the identity, so the policy name cannot change it.
        for name in ["Authorize", "NeverPut"] {
            let calls = [
                (
                    "PutIdentityPolicy",
                    v1(
                        &router,
                        case,
                        "PutIdentityPolicy",
                        &[
                            ("Identity", (*ghost).to_string()),
                            ("PolicyName", name.to_string()),
                            ("Policy", policy(ghost)),
                        ],
                    )
                    .await,
                ),
                (
                    "GetIdentityPolicies",
                    v1(
                        &router,
                        case,
                        "GetIdentityPolicies",
                        &[
                            ("Identity", (*ghost).to_string()),
                            ("PolicyNames.member.1", name.to_string()),
                        ],
                    )
                    .await,
                ),
                (
                    "DeleteIdentityPolicy",
                    v1(
                        &router,
                        case,
                        "DeleteIdentityPolicy",
                        &[
                            ("Identity", (*ghost).to_string()),
                            ("PolicyName", name.to_string()),
                        ],
                    )
                    .await,
                ),
            ];
            for (operation, answered) in calls {
                assert_eq!(
                    answered.status, 400,
                    "case {case:?} ({operation}, {name:?}): expected HTTP 400, got {} with {}",
                    answered.status, answered.text
                );
                assert_eq!(
                    (answered.code(), answered.message()),
                    (
                        "InvalidParameterValue".to_string(),
                        INVALID_POLICY_IDENTITY.to_string()
                    ),
                    "case {case:?} ({operation}, {name:?}): expected the invalid-identity \
                     refusal, got {:?}",
                    (answered.code(), answered.message())
                );
                assert!(
                    !answered.text.contains(ghost),
                    "case {case:?} ({operation}, {name:?}): the refusal names no identity, got \
                     {}",
                    answered.text
                );
            }
        }

        // The LISTING refuses nothing: such an identity is reported as carrying no policy.
        let listed = policy_names(&router, case, ghost).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected no policy listed for an identity the account does not \
             hold, got {listed:?}"
        );

        // The v2 counterpart of the write answers its own refusal, naming the identity.
        // Only for a row that names the identity as a NAME: the v2 surface addresses an
        // identity by a path segment, which an identity ARN's own slashes are not.
        if ghost.contains('/') {
            continue;
        }
        let v2_refused = v2(
            &router,
            case,
            "POST",
            &format!("/v2/email/identities/{ghost}/policies/Authorize"),
            Some(json!({ "Policy": policy(ghost) })),
        )
        .await;
        assert_eq!(
            (v2_refused.status, v2_refused.code(), v2_refused.message()),
            (
                404,
                "NotFoundException".to_string(),
                email_identity_absent(ghost)
            ),
            "case {case:?}: expected the v2 not-found refusal, got {} with {}",
            v2_refused.status,
            v2_refused.text
        );
    }

    // The verified identity is untouched by every refusal above, and the same policy name
    // the refusals carried is still accepted on it through the other API: the refusals
    // were about the identity, not about the policy or the API.
    let listed = policy_names(&router, "after the refusals", verified).await;
    assert_eq!(
        listed,
        vec!["Authorize".to_string()],
        "case after the refusals: expected the verified identity to keep its policy, got \
         {listed:?}"
    );
    let accepted: Value = v2_ok(
        &router,
        "after the refusals",
        "POST",
        &format!("/v2/email/identities/{verified}/policies/Delegate"),
        Some(json!({ "Policy": policy(verified) })),
    )
    .await;
    let _ = accepted;
    let listed = policy_names(&router, "after the v2 write", verified).await;
    assert_eq!(
        listed,
        vec!["Authorize".to_string(), "Delegate".to_string()],
        "case after the v2 write: expected both policies on the verified identity, got \
         {listed:?}"
    );
}
