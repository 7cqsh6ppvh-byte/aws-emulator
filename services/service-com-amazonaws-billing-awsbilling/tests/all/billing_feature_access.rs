// SPDX-License-Identifier: CC0-1.0

//! The per-feature access gate on the billing-preference operations, end to end
//! over the awsJson1_0 wire.
//!
//! One rule, asserted over every `BillingFeature` the model declares: the
//! preferences of a feature outside `state::ORGANIZATION_SCOPED_FEATURES` are
//! the account's own, reachable whatever its standing, while the preferences of
//! one INSIDE that set are an organization-wide setting and are reachable only
//! by the management account of an organization. Which account that is belongs
//! to AWS Organizations, so the gate reads it off THAT service's store when the
//! decision is made — the standing is reachable, not a constant. A request
//! naming a feature the caller cannot reach is refused 403
//! `AccessDeniedException` — on the read and on the write alike, since the
//! decision is per feature and not per operation — before anything is read or
//! written, so a refused read is distinguishable from an empty one and a refused
//! write stores nothing.
//!
//! The rows span what the rule generalises over: which feature (every value the
//! model's enum declares, including the two read-only history features), the
//! caller's organization standing (none, an organization another account
//! manages, an organization the caller manages), and which of the two
//! operations asks.
//!
//! The wire path that establishes the standing — a client calling
//! `Organizations:CreateOrganization` — is pinned in
//! `core/router/tests/all/billing_preference_features_need_an_organization.rs`;
//! only a cross-service suite can drive it.
//!
//! The harness (`call`, `error_code`, …) is the one `billing_views.rs` owns.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::BILLING_FEATURE_VALUES;
use service_com_amazonaws_billing_awsbilling::state::ORGANIZATION_SCOPED_FEATURES;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use crate::billing_views::{
    call, error_code, set_organization_management_account, standalone_emulator_with_engine,
    ACCOUNT_ID,
};
use crate::rejection_fidelity::message;

/// Every `BillingFeature` the model declares, taken from the crate's own
/// rendering of that enum. Source:
/// `smithy_query(query="shape", shape="com.amazonaws.billing#BillingFeature")`,
/// which `ops::types::BILLING_FEATURE_VALUES` is generated from.
pub(crate) const ALL_FEATURES: &[&str] = BILLING_FEATURE_VALUES;

/// An account that is not the one every request here authenticates as — the
/// management account of the organization in the world where the caller manages
/// none.
const OTHER_ACCOUNT: &str = "111111111111";

/// The two features the model marks read-only: "The history features
/// (RI_SHARING_HISTORY and CREDIT_SHARING_HISTORY) are read-only and cannot be
/// updated" (`UpdateBillingPreferences$feature` doc). An update of one is
/// refused 400 `ValidationException` — but only once the access gate has let the
/// request through.
const HISTORY_FEATURES: &[&str] = &["CREDIT_SHARING_HISTORY", "RI_SHARING_HISTORY"];

/// A preference key that is legal for every feature whose key space the model
/// leaves to the caller — every feature under test except the two whose
/// documented key form scopes their keys to one resource
/// (`CREDIT_PREFERENCE_OPTIONS`, whose keys name one credit, and
/// [`BENEFIT_FEATURE`], whose keys name one Reserved Instance or Savings Plan).
pub(crate) const PLAIN_KEY: &str = "sharing";

/// The `creditId` the credit this suite seeds carries, and the key naming it.
///
/// `CREDIT_PREFERENCE_OPTIONS` keys identify ONE credit, which has to be a credit
/// the consolidated billing family holds, so the id is a modelled `CreditId`
/// (1..32 characters of `^[0-9]+$`) and [`seed_credit`] puts that credit in the
/// store.
pub(crate) const CREDIT_ID: &str = "1";

/// The key `CREDIT_PREFERENCE_OPTIONS` takes, in the documented
/// `credit/{creditId}/{option}` form, naming the credit [`CREDIT_ID`].
pub(crate) const CREDIT_KEY: &str = "credit/1/status";

/// Put the credit [`CREDIT_KEY`] names in the store, as the billing systems that
/// mint credits would, so a write of that key is about the access gate rather
/// than about the credit lookup.
pub(crate) fn seed_credit(engine: &Arc<engine::InMemoryEngine>) {
    crate::credits::seed(engine, vec![crate::credits::credit(CREDIT_ID, ACCOUNT_ID)]);
}

/// The feature whose preferences belong to ONE Reserved Instance or Savings
/// Plan rather than to the account, so a read of it has to name the benefit:
/// "For `BENEFIT_LEVEL_SHARING`, this filter is required"
/// (`smithy_query(query="shape", shape="GetBillingPreferencesRequest")`,
/// member `filters`).
pub(crate) const BENEFIT_FEATURE: &str = "BENEFIT_LEVEL_SHARING";

/// The benefit a read of [`BENEFIT_FEATURE`] names, in the documented
/// `benefit/{ri|sp}/{benefitId}` form the same doc states.
pub(crate) const BENEFIT_IDENTIFIER: &str = "benefit/ri/AAA";

/// The key an update of [`BENEFIT_FEATURE`] carries, in the documented
/// `benefit/{ri|sp}/{benefitId}/sharing/{attribute}/{value}` form its keys are
/// listed in (`smithy_query(query="doc",
/// shape="UpdateBillingPreferencesRequest", member="billingPreferencesPerKey")`),
/// naming the benefit [`BENEFIT_IDENTIFIER`]. The per-key rules of that feature
/// are pinned in `tests/all/benefit_level_sharing_keys.rs`.
pub(crate) const BENEFIT_KEY: &str = "benefit/ri/AAA/sharing/mode/prioritized";

/// The key an update of `feature` carries.
pub(crate) fn key_for(feature: &str) -> &'static str {
    if feature == "CREDIT_PREFERENCE_OPTIONS" {
        return CREDIT_KEY;
    }
    if feature == BENEFIT_FEATURE {
        return BENEFIT_KEY;
    }
    PLAIN_KEY
}

/// `GetBillingPreferences` for one feature: a request that satisfies the
/// modelled per-feature filter rule, so every row below is about the access gate
/// rather than about the filter (pinned in
/// `tests/all/benefit_level_sharing_filter.rs`).
pub(crate) fn get_body(feature: &str) -> Value {
    if feature == BENEFIT_FEATURE {
        return json!({
            "features": [feature],
            "filters": [{ "name": "PREFERENCE_KEY", "value": [BENEFIT_IDENTIFIER] }],
        });
    }
    json!({ "features": [feature] })
}

/// `UpdateBillingPreferences` for one feature, setting that feature's key.
pub(crate) fn update_body(feature: &str) -> Value {
    json!({
        "feature": feature,
        "billingPreferencesPerKey": [{ "key": key_for(feature), "value": "ENABLED" }],
    })
}

/// Put the caller in the world an organization-wide feature's preferences are
/// reachable in: an organization the calling account manages, recorded in AWS
/// Organizations' store exactly as its own `CreateOrganization` records one.
pub(crate) fn manage_an_organization(engine: &Arc<engine::InMemoryEngine>) {
    set_organization_management_account(engine, Some(ACCOUNT_ID));
}

/// How many preference keys the store holds.
fn stored_keys(engine: &Arc<engine::InMemoryEngine>) -> usize {
    engine
        .state::<service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState>()
        .lock()
        .billing_preferences
        .len()
}

/// Whether the caller reaches `feature`'s preferences while it manages
/// `management_account`'s organization (`None`: no organization at all).
fn reachable(feature: &str, management_account: Option<&str>) -> bool {
    !ORGANIZATION_SCOPED_FEATURES.contains(&feature) || management_account == Some(ACCOUNT_ID)
}

/// Assert one call is the modeled 403 `AccessDeniedException`, whose message is
/// built from the account, the operation and the feature the decision was made
/// from.
async fn assert_denied(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
    feature: &str,
) {
    let (status, answer) = call(router, operation, body).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (403, "AccessDeniedException"),
        "case {case:?}: expected 403 AccessDeniedException, got {status} {answer:?}"
    );
    let stated = message(&answer);
    for expected in [feature, ACCOUNT_ID, operation] {
        assert!(
            stated.contains(expected),
            "case {case:?}: the refusal is built from {expected:?}, got {stated:?}"
        );
    }
}

/// The organization standings the rows below span: no organization — how a fresh
/// emulator stands up — one another account manages, and one the caller manages.
const STANDINGS: &[Option<&str>] = &[None, Some(OTHER_ACCOUNT), Some(ACCOUNT_ID)];

#[tokio::test]
async fn a_feature_the_caller_cannot_reach_is_refused_on_both_operations() {
    // Every feature, both operations, every organization standing: the gate is
    // the same decision for a read and for a write, and the standing is the ONLY
    // thing that changes between the worlds of each row.
    for standing in STANDINGS {
        for feature in ALL_FEATURES {
            let (router, engine) = standalone_emulator_with_engine();
            seed_credit(&engine);
            set_organization_management_account(&engine, *standing);
            let case = format!("{feature} while the organization is managed by {standing:?}");

            if !reachable(feature, *standing) {
                assert_denied(&router, &case, "GetBillingPreferences", &get_body(feature), feature)
                    .await;
                assert_denied(
                    &router,
                    &case,
                    "UpdateBillingPreferences",
                    &update_body(feature),
                    feature,
                )
                .await;
                assert_eq!(
                    stored_keys(&engine),
                    0,
                    "case {case:?}: a refused write stores nothing"
                );
                continue;
            }

            // A feature this caller reaches: the read answers, and the write
            // lands unless the model makes the feature read-only.
            let (status, read) = call(&router, "GetBillingPreferences", &get_body(feature)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the read to answer, got {status} {read:?}"
            );
            let (status, written) =
                call(&router, "UpdateBillingPreferences", &update_body(feature)).await;
            let (expected_status, expected_code) = if HISTORY_FEATURES.contains(feature) {
                (400, "ValidationException")
            } else {
                (200, "")
            };
            assert_eq!(
                (status, error_code(&written).as_str()),
                (expected_status, expected_code),
                "case {case:?}: expected {expected_status}, got {status} {written:?}"
            );
            assert_eq!(
                stored_keys(&engine),
                usize::from(expected_status == 200),
                "case {case:?}: the store holds exactly what the accepted write set"
            );
        }
    }
}

#[tokio::test]
async fn a_refused_read_is_distinguishable_from_an_empty_one() {
    // The point of the gate: "no access to this feature" and "this feature has
    // no preferences" are different answers. Every row is an organization-wide
    // feature, read while the caller manages an organization and while it does
    // not — the store is empty in both halves, so only the gate can tell them
    // apart.
    for feature in ORGANIZATION_SCOPED_FEATURES {
        let (router, engine) = standalone_emulator_with_engine();
        manage_an_organization(&engine);

        let (status, empty) = call(&router, "GetBillingPreferences", &get_body(feature)).await;
        assert_eq!(
            (status, empty["billingPreferences"].as_array().map(Vec::len)),
            (200, Some(0)),
            "case {feature:?}: a reachable feature with nothing set reports an empty list, \
             got {status} {empty:?}"
        );

        set_organization_management_account(&engine, None);
        assert_denied(
            &router,
            feature,
            "GetBillingPreferences",
            &get_body(feature),
            feature,
        )
        .await;
    }
}

#[tokio::test]
async fn the_gate_is_per_feature_so_one_feature_s_refusal_is_not_another_s() {
    // A caller that cannot reach the organization-wide features still reaches
    // every other one: the decision is keyed by feature, so refusing every
    // feature would fail this, and so would refusing none.
    let (router, engine) = standalone_emulator_with_engine();
    for standing in STANDINGS {
        set_organization_management_account(&engine, *standing);
        for feature in ALL_FEATURES {
            let case = format!("{feature} while the organization is managed by {standing:?}");
            let body = get_body(feature);
            if reachable(feature, *standing) {
                let (status, answer) = call(&router, "GetBillingPreferences", &body).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: a reachable feature still answers, got {status} {answer:?}"
                );
            } else {
                assert_denied(&router, &case, "GetBillingPreferences", &body, feature).await;
            }
        }
    }
}

#[tokio::test]
async fn the_default_account_reaches_every_feature_except_the_organization_wide_ones() {
    // The seeded account: an account in no organization, which is the state the
    // emulator stands up with, so no test here sets anything first. The
    // organization-wide features are refused it; every other one answers.
    let (router, _engine) = standalone_emulator_with_engine();

    for feature in ALL_FEATURES {
        let gated = ORGANIZATION_SCOPED_FEATURES.contains(feature);
        let case = format!("default state, {feature}");
        if gated {
            assert_denied(
                &router,
                &case,
                "GetBillingPreferences",
                &get_body(feature),
                feature,
            )
            .await;
        } else {
            let (status, answer) = call(&router, "GetBillingPreferences", &get_body(feature)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a feature outside the set answers, got {status} {answer:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_organization_opens_the_gated_features_for_the_rest_of_the_process() {
    // The gate reads the standing when the decision is made, so the SAME engine
    // refuses a feature and then serves it once the organization is recorded —
    // and what the write then stored reads back through the paired read.
    let (router, engine) = standalone_emulator_with_engine();
    for feature in ORGANIZATION_SCOPED_FEATURES {
        assert_denied(
            &router,
            feature,
            "UpdateBillingPreferences",
            &update_body(feature),
            feature,
        )
        .await;
    }

    manage_an_organization(&engine);

    for feature in ORGANIZATION_SCOPED_FEATURES {
        if HISTORY_FEATURES.contains(feature) {
            continue;
        }
        let (status, written) =
            call(&router, "UpdateBillingPreferences", &update_body(feature)).await;
        assert_eq!(
            status, 200,
            "case {feature:?}: expected the write to be served, got {status} {written:?}"
        );
        let (status, read) = call(&router, "GetBillingPreferences", &get_body(feature)).await;
        let reported: Vec<(&str, &str)> = read["billingPreferences"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["key"].as_str().unwrap_or_default(),
                            entry["value"].as_str().unwrap_or_default(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            (status, reported.as_slice()),
            (200, [(key_for(feature), "ENABLED")].as_slice()),
            "case {feature:?}: the stored preference reads back, got {status} {read:?}"
        );
    }
}
