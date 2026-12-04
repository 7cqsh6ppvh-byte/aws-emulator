// SPDX-License-Identifier: CC0-1.0

//! The per-identity-provider CEILING on role-mapping rules, and the WORDING of the refusal
//! that crosses it.
//!
//! RULE: a `SetIdentityPoolRoles` mapping may carry as many rules as one identity provider
//! may be given — 25, from `RulesConfigurationType$Rules`' own doc, "An array of rules. You
//! can specify up to 25 rules per identity provider"
//! (`smithy_query(query="shape",shape="RulesConfigurationType")`) — and a mapping carrying
//! more is refused `InvalidParameterException` (HTTP 400) with AWS's fixed sentence `The
//! number of rules in the request exceeded <limit>.`, whose only variable part is that
//! limit: the sentence names neither the provider the mapping is keyed by, nor the member
//! the rules arrived in, nor how many rules the request carried, and the pool keeps the
//! configuration it already had.
//!
//! The ceiling is PER PROVIDER, so the two sides of it are asserted together: every mapping
//! of a call may carry the full 25, however many providers the call maps, and one rule past
//! 25 for a single provider is what the refusal is about.
//!
//! Each case asserts the rule over a TABLE spanning the class, its rows differing along what
//! the rule generalises over: how far past the ceiling the mapping is, which provider it is
//! keyed by, how many mappings the call carries and where the oversized one sits among them.
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the same
//! `MultiServiceRouter` the production router builds.

use serde_json::{json, Map, Value};

use crate::identity_pool_flow::{error_code, Emulator};
use crate::identity_pool_roles::{role_arn, rules};

/// The most mapping rules ONE identity provider may be given, from the model's own doc for
/// `RulesConfigurationType$Rules`: "An array of rules. You can specify up to 25 rules per
/// identity provider." The modelled `@length` on that list is `1..400`, which is wider, so
/// the rows below stay inside the modelled bound and cross only this documented ceiling.
const MAX_RULES_PER_PROVIDER: usize = 25;

/// The modelled `@length` maximum of `RulesConfigurationType$Rules`, the widest list a
/// request may carry at all (`smithy_query(query="shape",shape="RulesConfigurationType")`).
const MODELLED_MAX_RULES: usize = 400;

/// The providers every pool below DECLARES, so each `RoleMappings` key names a provider its
/// pool is configured with — a mapping keyed by a provider the pool is not fronted by is
/// refused on its key instead (`provider_configured_role_mappings`' rule). The last two are
/// the user-pool-and-app-client spelling `SetIdentityPoolRolesInput$RoleMappings` documents
/// ("cognito-idp.us-east-1.amazonaws.com/us-east-1_abcdefghi:app_client_id").
const DECLARED_PROVIDERS: [&str; 4] = [
    "graph.facebook.com",
    "accounts.google.com",
    "cognito-idp.us-east-1.amazonaws.com/us-east-1_ceiling01:ceilingclienta",
    "cognito-idp.us-east-1.amazonaws.com/us-east-1_ceiling01:ceilingclientb",
];

/// A complete `Rules` mapping carrying `count` rules.
fn mapping(count: usize) -> Value {
    json!({
        "Type": "Rules",
        "AmbiguousRoleResolution": "Deny",
        "RulesConfiguration": {"Rules": rules(count)},
    })
}

/// A `RoleMappings` map built from `(provider, rule count)` pairs.
fn role_mappings(entries: &[(&str, usize)]) -> Value {
    let mut mappings = Map::new();
    for (provider, count) in entries {
        mappings.insert((*provider).to_string(), mapping(*count));
    }
    Value::Object(mappings)
}

/// The `SetIdentityPoolRoles` request for one `RoleMappings` map.
fn set_request(pool_id: &str, authenticated: &str, mappings: &Value) -> Value {
    json!({
        "IdentityPoolId": pool_id,
        "Roles": {"authenticated": authenticated},
        "RoleMappings": mappings.clone(),
    })
}

/// The message an error response carries.
fn message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: an error response carries a message: {body}"))
        .to_string()
}

#[tokio::test]
async fn a_mapping_past_the_rule_ceiling_is_awss_fixed_sentence_and_changes_nothing() {
    let emulator = Emulator::new();
    let pool_id = emulator
        .pool_with_providers("rule-ceiling-refusals", true, &DECLARED_PROVIDERS)
        .await;
    let authenticated = role_arn("Cognito_ceilingAuth_Role");
    let expected = format!("The number of rules in the request exceeded {MAX_RULES_PER_PROVIDER}.");

    // The configuration every refusal below must leave exactly as it is.
    let stored = role_mappings(&[(DECLARED_PROVIDERS[0], MAX_RULES_PER_PROVIDER)]);
    emulator
        .ok(
            "SetIdentityPoolRoles",
            &set_request(&pool_id, &authenticated, &stored),
        )
        .await;

    // (case, the mappings the call carries, the rule count that crosses the ceiling) — the
    // rows differ along how far past 25 one provider's mapping is, which provider carries
    // it, how many mappings the call sends and where the oversized one sits among them.
    let rows: Vec<(&str, Value, usize)> = vec![
        (
            "one rule past the ceiling, on a public provider",
            role_mappings(&[(DECLARED_PROVIDERS[0], MAX_RULES_PER_PROVIDER + 1)]),
            MAX_RULES_PER_PROVIDER + 1,
        ),
        (
            "two rules past the ceiling, on another public provider",
            role_mappings(&[(DECLARED_PROVIDERS[1], MAX_RULES_PER_PROVIDER + 2)]),
            MAX_RULES_PER_PROVIDER + 2,
        ),
        (
            "one rule past the ceiling, on a user pool and app client",
            role_mappings(&[(DECLARED_PROVIDERS[2], MAX_RULES_PER_PROVIDER + 1)]),
            MAX_RULES_PER_PROVIDER + 1,
        ),
        (
            "the widest list the model admits, on one provider",
            role_mappings(&[(DECLARED_PROVIDERS[3], MODELLED_MAX_RULES)]),
            MODELLED_MAX_RULES,
        ),
        (
            "an oversized mapping after a conforming one",
            role_mappings(&[
                (DECLARED_PROVIDERS[0], MAX_RULES_PER_PROVIDER),
                (DECLARED_PROVIDERS[1], MAX_RULES_PER_PROVIDER + 1),
            ]),
            MAX_RULES_PER_PROVIDER + 1,
        ),
        (
            "an oversized mapping before a conforming one",
            role_mappings(&[
                (DECLARED_PROVIDERS[0], MAX_RULES_PER_PROVIDER + 3),
                (DECLARED_PROVIDERS[1], 1),
            ]),
            MAX_RULES_PER_PROVIDER + 3,
        ),
    ];

    for (case, mappings, submitted) in rows {
        let (status, body) = emulator
            .call(
                "SetIdentityPoolRoles",
                &set_request(&pool_id, &authenticated, &mappings),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "InvalidParameterException"),
            "case {case:?}: expected (400, InvalidParameterException), got ({status}, {body})"
        );
        let answered = message(case, &body);
        assert_eq!(
            answered, expected,
            "case {case:?}: expected AWS's wording {expected:?}, got {answered:?}"
        );
        // The sentence's only variable part is the ceiling, so nothing the request supplied
        // is read back out of it: not the count it sent, and not the provider it keyed the
        // mapping by.
        assert!(
            !answered.contains(&submitted.to_string()),
            "case {case:?}: the message states the ceiling, not the submitted count \
             {submitted}, got {answered:?}"
        );
        for provider in DECLARED_PROVIDERS {
            assert!(
                !answered.contains(provider),
                "case {case:?}: the message names no provider, got {answered:?}"
            );
        }

        let got = emulator
            .ok("GetIdentityPoolRoles", &json!({"IdentityPoolId": &pool_id}))
            .await;
        assert_eq!(
            got["RoleMappings"], stored,
            "case {case:?}: a refused call leaves the stored RoleMappings alone, got {got}"
        );
    }
}

#[tokio::test]
async fn every_provider_of_a_call_may_carry_the_full_ceiling() {
    let emulator = Emulator::new();
    let pool_id = emulator
        .pool_with_providers("rule-ceiling-served", true, &DECLARED_PROVIDERS)
        .await;
    let authenticated = role_arn("Cognito_ceilingAuth_Role");

    // (case, the mappings the call carries) — the ceiling is per provider, so a call mapping
    // several providers may carry it once per provider, however many rules that is in total.
    let rows: Vec<(&str, Value)> = vec![
        (
            "one provider on the ceiling",
            role_mappings(&[(DECLARED_PROVIDERS[0], MAX_RULES_PER_PROVIDER)]),
        ),
        (
            "one provider one rule below the ceiling",
            role_mappings(&[(DECLARED_PROVIDERS[1], MAX_RULES_PER_PROVIDER - 1)]),
        ),
        (
            "two app clients of one user pool, each on the ceiling",
            role_mappings(&[
                (DECLARED_PROVIDERS[2], MAX_RULES_PER_PROVIDER),
                (DECLARED_PROVIDERS[3], MAX_RULES_PER_PROVIDER),
            ]),
        ),
        (
            "every declared provider on the ceiling at once",
            role_mappings(
                &DECLARED_PROVIDERS
                    .iter()
                    .map(|provider| (*provider, MAX_RULES_PER_PROVIDER))
                    .collect::<Vec<(&str, usize)>>(),
            ),
        ),
    ];

    for (case, mappings) in rows {
        let (status, body) = emulator
            .call(
                "SetIdentityPoolRoles",
                &set_request(&pool_id, &authenticated, &mappings),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        let got = emulator
            .ok("GetIdentityPoolRoles", &json!({"IdentityPoolId": &pool_id}))
            .await;
        assert_eq!(
            got["RoleMappings"], mappings,
            "case {case:?}: the stored mappings are what the call sent, got {got}"
        );
    }
}
