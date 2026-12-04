// SPDX-License-Identifier: CC0-1.0

//! The WORDING of the not-found refusal the identity-provider operations answer with,
//! pinned over a table of the requests that produce it.
//!
//! The RULE under test: the `ResourceNotFoundException` an operation addressing a
//! `(cluster, configuration)` pair answers with carries the service's single fixed
//! sentence ([`RESOURCE_NOT_FOUND_MESSAGE`]) and NO identity member — so the payload is
//! the same byte for byte whatever the request named, whichever half of the pair is
//! missing, however it came to be missing, and whichever of the two operations that
//! address the pair was called. Nothing of the request is interpolated into it: a
//! client that branches on the text reads one string, not one per configuration name.
//!
//! The rows differ along what the rule generalises over: the configuration name (its
//! length, its character set, its casing, whether it looks generated), the cluster half
//! (one that carries configurations, one that was never created), whether the request
//! carries a `clientRequestToken`, and whether the configuration was never there or was
//! taken off the cluster by a completed disassociation. The members the payload must
//! leave unset are the optional identity members
//! `ResourceNotFoundException` models (`clusterName`, `nodegroupName`,
//! `fargateProfileName`, `addonName`, `subscriptionId` — from
//! `smithy_query(query="shape",shape="ResourceNotFoundException")`).
//!
//! The harness is the shared one: `wire`'s request driver, and the identity-provider
//! drivers `identity_provider_config_not_found` and
//! `identity_provider_disassociation_not_found` own.

use service_com_amazonaws_eks_awswesleyfrontend::state::RESOURCE_NOT_FOUND_MESSAGE;

use crate::cluster_lifecycle::REGION;
use crate::identity_provider_config_not_found::{
    active_cluster_in, associate_in, describe_config_in,
};
use crate::identity_provider_disassociation_not_found::{
    disassociate_in, disassociate_with_token_in,
};
use crate::wire::{emulator, error_code, read_until, Answer};

/// The optional identity members of `ResourceNotFoundException`, which an operation
/// reporting a resource INSIDE a cluster leaves unset: it does not disclose which half
/// of the pair it could not resolve. From
/// `smithy_query(query="shape",shape="ResourceNotFoundException")`.
const IDENTITY_MEMBERS: &[&str] = &[
    "clusterName",
    "nodegroupName",
    "fargateProfileName",
    "addonName",
    "subscriptionId",
];

/// Assert the WHOLE refusal payload of a pair-addressing identity-provider call:
/// 404, the error code, the one fixed sentence, no member beside the message, and
/// nothing of the request echoed in that message.
fn assert_generic_not_found(case: &str, answer: &Answer, named: &[&str]) {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: expected HTTP 404, got {answer:?}"
    );
    assert_eq!(
        error_code(answer),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {answer:?}"
    );
    assert_eq!(
        answer.message(),
        RESOURCE_NOT_FOUND_MESSAGE,
        "case {case:?}: expected the fixed not-found sentence, got {:?}",
        answer.message()
    );
    for member in IDENTITY_MEMBERS {
        assert!(
            answer.body.get(member).is_none(),
            "case {case:?}: the payload must not set {member:?}, got {answer:?}"
        );
    }
    // Nothing BESIDE the message, either: the only other key a restJson1 error
    // envelope carries is the `__type` the error code is read from.
    if let Some(members) = answer.body.as_object() {
        let unexpected: Vec<&String> = members
            .keys()
            .filter(|key| !matches!(key.as_str(), "message" | "__type"))
            .collect();
        assert!(
            unexpected.is_empty(),
            "case {case:?}: the payload must carry only the message, got {unexpected:?} as well"
        );
    }
    let message = answer.message();
    for value in named {
        // A value the fixed sentence ALREADY contains (a single letter, say) says
        // nothing about echoing, so only the rest are looked for.
        if value.is_empty() || RESOURCE_NOT_FOUND_MESSAGE.contains(value) {
            continue;
        }
        assert!(
            !message.contains(value),
            "case {case:?}: the message must not echo the request's {value:?}, got {message:?}"
        );
    }
}

/// The configuration names the table varies over: the shape a generated name has, the
/// shortest possible one, mixed case, punctuation the API's plain-string `name` member
/// admits (`IdentityProviderConfig$name` carries no pattern), digits only, a long name,
/// whitespace and non-ASCII. None of them may reach the message.
fn absent_configuration_names() -> Vec<String> {
    vec![
        "oidc-77fc452e19d0".to_string(),
        "a".to_string(),
        "A-Name-In-Mixed-Case".to_string(),
        "config.with.dots_and_underscores-123".to_string(),
        "0123456789".to_string(),
        "name with spaces".to_string(),
        "ünïcodé-config".to_string(),
        "l".repeat(200),
    ]
}

// ---------------------------------------------------------------------------
// RULE: the refusal text does not depend on the request. Every absent pair, across
// both operations that address a pair, answers the identical payload.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_not_found_payload_does_not_vary_with_what_the_request_named() {
    let router = emulator();

    // One cluster carries a configuration, so "not found" is never about an empty
    // store; the other half of the table names a cluster that was never created.
    active_cluster_in(&router, REGION, "idp-wording-holder").await;
    let associated = associate_in(&router, REGION, "idp-wording-holder", "kept-config").await;
    assert_eq!(
        associated.status, 200,
        "setup: the association must succeed, got {associated:?}"
    );
    read_until(
        "kept-config",
        "the clock owes the association its ACTIVE configuration",
        || describe_config_in(&router, REGION, "idp-wording-holder", "kept-config"),
        |answer| answer.body["identityProviderConfig"]["oidc"]["status"] == "ACTIVE",
    )
    .await;

    // Every message the table produces, so one distinct value can be asserted over the
    // whole class rather than row by row.
    let mut messages: Vec<(String, String)> = Vec::new();

    for cluster in ["idp-wording-holder", "never-created-cluster"] {
        for config_name in absent_configuration_names() {
            let named = [cluster, config_name.as_str()];

            let disassociated = disassociate_in(&router, REGION, cluster, &config_name).await;
            let case = format!("disassociate {cluster:?} / {config_name:?}");
            assert_generic_not_found(&case, &disassociated, &named);
            messages.push((case, disassociated.message()));

            // The sibling operation addressing the SAME pair: one 404, not two
            // different ones, is what lets a teardown read "already gone" once.
            let described = describe_config_in(&router, REGION, cluster, &config_name).await;
            let case = format!("describe {cluster:?} / {config_name:?}");
            assert_generic_not_found(&case, &described, &named);
            assert_eq!(
                described.body, disassociated.body,
                "case {case:?}: the two operations addressing one pair must answer the \
                 same payload, got {:?} and {:?}",
                described.body, disassociated.body
            );
            messages.push((case, described.message()));

            // A token identifies no update here, so it cannot change the refusal.
            let with_token = disassociate_with_token_in(
                &router,
                REGION,
                cluster,
                &config_name,
                Some("1f0c6f4a-token-never-seen-before"),
            )
            .await;
            let case = format!("disassociate with a token {cluster:?} / {config_name:?}");
            assert_generic_not_found(&case, &with_token, &named);
            messages.push((case, with_token.message()));
        }
    }

    let (first_case, first_message) = messages
        .first()
        .cloned()
        .expect("the table produces at least one refusal");
    for (case, message) in &messages {
        assert_eq!(
            message, &first_message,
            "case {case:?}: the sentence must be the one case {first_case:?} answered \
             ({first_message:?}), got {message:?}"
        );
    }

    // CONTROL: the pair that IS there is served, so the rows above are about absence
    // and not about the operation refusing everything.
    let accepted = disassociate_in(&router, REGION, "idp-wording-holder", "kept-config").await;
    assert_eq!(
        accepted.status, 200,
        "case the configuration that is there: expected 200, got {accepted:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE (same rule, reached through the lifecycle): a configuration a COMPLETED
// disassociation took off the cluster is absent, so asking to disassociate it again
// answers that same fixed payload — the idempotent-teardown path.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn re_disassociating_a_removed_configuration_answers_the_same_payload() {
    let router = emulator();
    active_cluster_in(&router, REGION, "idp-wording-cycle").await;

    for config_name in ["cycled-config", "oidc-77fc452e19d0"] {
        let associated = associate_in(&router, REGION, "idp-wording-cycle", config_name).await;
        assert_eq!(
            associated.status, 200,
            "case {config_name:?}: setup association, got {associated:?}"
        );
        read_until(
            config_name,
            "the clock owes the association its ACTIVE configuration",
            || describe_config_in(&router, REGION, "idp-wording-cycle", config_name),
            |answer| answer.body["identityProviderConfig"]["oidc"]["status"] == "ACTIVE",
        )
        .await;

        let disassociated =
            disassociate_in(&router, REGION, "idp-wording-cycle", config_name).await;
        assert_eq!(
            disassociated.status, 200,
            "case {config_name:?}: the first disassociation must be accepted, got \
             {disassociated:?}"
        );
        // The configuration is gone only once the clock completes that update.
        read_until(
            config_name,
            "the disassociated configuration left the cluster",
            || describe_config_in(&router, REGION, "idp-wording-cycle", config_name),
            |answer| answer.status == 404,
        )
        .await;

        let again = disassociate_in(&router, REGION, "idp-wording-cycle", config_name).await;
        assert_generic_not_found(
            &format!("re-disassociate {config_name:?}"),
            &again,
            &["idp-wording-cycle", config_name],
        );
        let described = describe_config_in(&router, REGION, "idp-wording-cycle", config_name).await;
        assert_eq!(
            again.body, described.body,
            "case {config_name:?}: the re-disassociation and the describe of the removed \
             configuration must answer the same payload, got {:?} and {:?}",
            again.body, described.body
        );
    }
}
