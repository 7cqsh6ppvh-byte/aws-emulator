// SPDX-License-Identifier: CC0-1.0

//! The keys `UpdateBillingPreferences` accepts for the feature whose
//! preferences belong to ONE Reserved Instance or Savings Plan, end to end over
//! the awsJson1_0 wire.
//!
//! Two rules, each asserted over a table.
//!
//! WHO may set a key: every key of a sharing feature may be set only by the
//! management account of the consolidated billing family, for each of the
//! features the model lists — "To set sharing keys (`RI_SHARING`,
//! `CREDIT_SHARING`, `CREDIT_LEVEL_SHARING`, `BENEFIT_LEVEL_SHARING`, and
//! sharing keys under `CREDIT_PREFERENCE_OPTIONS`), you must use the management
//! account of a consolidated billing family" (`smithy_query(query="doc",
//! shape="UpdateBillingPreferences")`). A caller that is not that account is
//! refused 403 `AccessDeniedException` and nothing is written; the control is
//! the one key of that list that is NOT a sharing key
//! (`credit/{creditId}/status`), which its owner may set either way.
//!
//! WHAT a key may look like: a feature whose documented key form scopes its
//! keys to one resource admits only keys of that form, and every key of one
//! request has to name the same resource — "All keys in a single request must be
//! valid for the specified `feature`… For `BENEFIT_LEVEL_SHARING`, all keys must
//! reference the same Reserved Instance or Savings Plan", whose keys are
//! `benefit/{ri|sp}/{benefitId}/sharing/costCategoryArn/{costCategoryArn}`,
//! `…/sharing/ruleName/{ruleName}` and
//! `…/sharing/mode/{prioritized|restricted}`
//! (`smithy_query(query="doc", shape="UpdateBillingPreferencesRequest",
//! member="billingPreferencesPerKey")`). A key outside that form is refused 400
//! `ValidationException`, and so is a request naming two benefits. Because the
//! form states what each segment carries, a segment of it is never re-read by
//! shape: a value of twelve digits is the Cost Category rule or ARN the form
//! says it is, not an account of the family — which an account-list key, under a
//! feature whose key space the model leaves to the caller, still is.
//!
//! The rows span what the rules generalise over: which sharing feature carries
//! the key, which account pays for the family, the benefit kind (`ri`, `sp`) and
//! id (including one that extends another's), the documented attribute and value
//! a key sets, how many keys one request carries and whether they agree on one
//! benefit, and the ways a key can fall outside the form (prefix, kind,
//! segment count, an empty segment, another feature's key form).
//!
//! The harness (`call`, `error_code`, …) is the one `billing_views.rs` owns; the
//! per-feature access gate those features sit behind is pinned in
//! `tests/all/billing_feature_access.rs`, and the read's own filter rule in
//! `tests/all/benefit_level_sharing_filter.rs`.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::SHARING_FEATURES;
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_feature_access::{manage_an_organization, seed_credit, CREDIT_ID, PLAIN_KEY};
use crate::billing_views::{call, error_code, standalone_emulator_with_engine, ACCOUNT_ID};
use crate::rejection_fidelity::message;

/// The feature whose preference keys belong to one Reserved Instance or Savings
/// Plan.
const FEATURE: &str = "BENEFIT_LEVEL_SHARING";

/// The feature only SOME of whose keys are sharing keys.
const CREDIT_FEATURE: &str = "CREDIT_PREFERENCE_OPTIONS";

/// The form a key of [`FEATURE`] takes, as the refusal of a key outside it
/// names the form.
const KEY_FORM: &str = "benefit/{ri|sp}/{benefitId}/sharing/{attribute}/{value}";

/// An account that is not the one every request here authenticates as: the payer
/// account of the family in the worlds where the caller is a member rather than
/// the management account.
const OTHER_PAYER: &str = "111111111111";

/// A pattern-valid 12-digit account id in no consolidated billing family this
/// store holds.
const OUTSIDE_ACCOUNT_ID: &str = "999999999999";

/// The sharing features the model's own sentence lists, written out here so the
/// expectation is independent of the crate constant it pins. Source: the
/// `UpdateBillingPreferences` doc sentence quoted in this file's header.
const DOCUMENTED_SHARING_FEATURES: &[&str] = &[
    "RI_SHARING",
    "CREDIT_SHARING",
    "CREDIT_LEVEL_SHARING",
    "BENEFIT_LEVEL_SHARING",
];

/// The benefits the rows below name. They span both kinds the documented form
/// admits (`ri`, `sp`), one id that is a PREFIX of another's (`AAA` against
/// `AAAB`), two benefits sharing an id across kinds, and an id carrying a digit
/// and a dash.
const BENEFITS: &[&str] = &[
    "benefit/ri/AAA",
    "benefit/ri/AAAB",
    "benefit/sp/AAA",
    "benefit/sp/0-9",
];

/// The attribute of a benefit's sharing each documented key sets, with a value
/// of the kind that attribute takes: a Cost Category ARN, a Cost Category rule
/// name, and each of the two sharing modes. Source: the three keys listed in the
/// `billingPreferencesPerKey` doc quoted in this file's header.
const DOCUMENTED_ATTRIBUTES: &[(&str, &str)] = &[
    (
        "costCategoryArn",
        "arn:aws:ce::000000000000:costcategory/Teams",
    ),
    ("ruleName", "Engineering"),
    ("mode", "prioritized"),
    ("mode", "restricted"),
];

/// One documented key of `benefit`.
fn benefit_key(benefit: &str, attribute: &str, value: &str) -> String {
    format!("{benefit}/sharing/{attribute}/{value}")
}

/// The key every row of the sharing-gate table sets under `feature`, and the
/// benefit a read of it has to name.
fn sharing_key_of(feature: &str) -> (String, Option<&'static str>) {
    match feature {
        FEATURE => (
            benefit_key(BENEFITS[0], "mode", "prioritized"),
            Some(BENEFITS[0]),
        ),
        CREDIT_FEATURE => (format!("credit/{CREDIT_ID}/sharing"), None),
        _ => (PLAIN_KEY.to_string(), None),
    }
}

/// One router over ONE shared engine, holding the credit [`CREDIT_ID`] and an
/// organization the caller manages — the standing the organization-wide features
/// among the sharing features are reachable behind — with `payer` as the
/// management account of the consolidated billing family.
fn emulator(payer: &str) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = standalone_emulator_with_engine();
    manage_an_organization(&engine);
    seed_credit(&engine);
    engine
        .state::<ComAmazonawsBillingAwsbillingState>()
        .lock()
        .billing_family_management_account_id = payer.to_string();
    (router, engine)
}

/// `UpdateBillingPreferences` for one feature and one or more keys, all set to
/// `ENABLED`.
async fn update(router: &MultiServiceRouter, feature: &str, keys: &[String]) -> (u16, Value) {
    let pairs: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "key": key, "value": "ENABLED" }))
        .collect();
    call(
        router,
        "UpdateBillingPreferences",
        &json!({ "feature": feature, "billingPreferencesPerKey": pairs }),
    )
    .await
}

/// What `GetBillingPreferences` reports for `feature`, as `(key, accountId)` per
/// entry. A feature whose preferences belong to one benefit is read by NAMING
/// that benefit, which its `filters` rule requires.
async fn stored(
    router: &MultiServiceRouter,
    feature: &str,
    benefit: Option<&str>,
) -> Vec<(String, Option<String>)> {
    let body = match benefit {
        Some(benefit) => json!({
            "features": [feature],
            "filters": [{ "name": "PREFERENCE_KEY", "value": [benefit] }],
        }),
        None => json!({ "features": [feature] }),
    };
    let (status, answer) = call(router, "GetBillingPreferences", &body).await;
    assert_eq!(
        status, 200,
        "case {feature:?}: the preference read must answer, got {status} {answer:?}"
    );
    answer["billingPreferences"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                entry["key"].as_str().unwrap_or_default().to_string(),
                entry
                    .get("accountId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        })
        .collect()
}

/// The keys a successful write of one feature reads back under it.
async fn stored_keys(
    router: &MultiServiceRouter,
    feature: &str,
    benefit: Option<&str>,
) -> Vec<String> {
    stored(router, feature, benefit)
        .await
        .into_iter()
        .map(|(key, _)| key)
        .collect()
}

#[tokio::test]
async fn the_sharing_features_are_the_ones_the_doc_lists() {
    // What the rows below stand for: the features whose every key is a sharing
    // key are exactly the ones the model's sentence names, less the feature only
    // some of whose keys are sharing keys.
    let mut held: Vec<&str> = SHARING_FEATURES.to_vec();
    held.sort_unstable();
    let mut documented: Vec<&str> = DOCUMENTED_SHARING_FEATURES.to_vec();
    documented.sort_unstable();
    assert_eq!(
        held, documented,
        "case \"the documented list\": expected the sharing features the doc lists, got {held:?}"
    );
}

#[tokio::test]
async fn a_sharing_key_is_set_only_by_the_family_management_account() {
    // Every sharing feature, under a caller that IS the family's payer account
    // and under one that is not: the only thing that changes between the two
    // worlds is which account pays for the family.
    let mut features: Vec<&str> = SHARING_FEATURES.to_vec();
    features.push(CREDIT_FEATURE);
    for feature in features {
        let (key, benefit) = sharing_key_of(feature);
        for payer in [ACCOUNT_ID, OTHER_PAYER] {
            let (router, _engine) = emulator(payer);
            let case = format!("{feature} {key} with payer {payer}");
            let (status, body) = update(&router, feature, std::slice::from_ref(&key)).await;
            if payer == ACCOUNT_ID {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the management account sets a sharing key, \
                     got {status} {body:?}"
                );
                assert_eq!(
                    stored_keys(&router, feature, benefit).await,
                    vec![key.clone()],
                    "case {case:?}: expected the stored key read back"
                );
                continue;
            }
            assert_eq!(
                (status, error_code(&body).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?}: expected the modeled refusal, got {status} {body:?}"
            );
            let stated = message(&body);
            for expected in [ACCOUNT_ID, key.as_str()] {
                assert!(
                    stated.contains(expected),
                    "case {case:?}: the refusal names {expected:?}, got {stated:?}"
                );
            }
            assert_eq!(
                stored_keys(&router, feature, benefit).await,
                Vec::<String>::new(),
                "case {case:?}: a refused key stores nothing"
            );
        }
    }
}

#[tokio::test]
async fn the_one_documented_non_sharing_key_is_set_by_its_owner() {
    // The control for the rule above: the gate is scoped to SHARING keys, so the
    // one key the same sentence singles out — `credit/{creditId}/status`, which
    // "you must own the credit or use the management account of its family" for —
    // is set by the account that owns the credit whoever pays for the family.
    let key = format!("credit/{CREDIT_ID}/status");
    for payer in [ACCOUNT_ID, OTHER_PAYER] {
        let (router, _engine) = emulator(payer);
        let case = format!("{key} with payer {payer}");
        let (status, body) = update(&router, CREDIT_FEATURE, std::slice::from_ref(&key)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the credit's owner sets its status, got {status} {body:?}"
        );
        assert_eq!(
            stored_keys(&router, CREDIT_FEATURE, None).await,
            vec![key.clone()],
            "case {case:?}: expected the stored key read back"
        );
    }
}

#[tokio::test]
async fn every_documented_key_of_a_benefit_is_stored_under_it() {
    // Both kinds the form admits, every documented attribute and value: a key of
    // the form is accepted and reads back under the benefit it names, and a
    // request carrying all of one benefit's keys stores all of them.
    for benefit in BENEFITS {
        let (router, _engine) = emulator(ACCOUNT_ID);
        for (attribute, value) in DOCUMENTED_ATTRIBUTES {
            let key = benefit_key(benefit, attribute, value);
            let (status, body) = update(&router, FEATURE, std::slice::from_ref(&key)).await;
            assert_eq!(
                status, 200,
                "case {key:?}: expected the documented key stored, got {status} {body:?}"
            );
            assert!(
                stored_keys(&router, FEATURE, Some(benefit))
                    .await
                    .contains(&key),
                "case {key:?}: expected the key read back under {benefit:?}, got {:?}",
                stored_keys(&router, FEATURE, Some(benefit)).await
            );
        }
    }

    // One request carrying the three documented keys of one benefit at once.
    let (router, _engine) = emulator(ACCOUNT_ID);
    let benefit = BENEFITS[0];
    let mut keys: Vec<String> = DOCUMENTED_ATTRIBUTES
        .iter()
        .filter(|(attribute, _)| *attribute != "mode")
        .map(|(attribute, value)| benefit_key(benefit, attribute, value))
        .collect();
    keys.push(benefit_key(benefit, "mode", "prioritized"));
    let (status, body) = update(&router, FEATURE, &keys).await;
    assert_eq!(
        status, 200,
        "case \"the three documented keys of one benefit\": got {status} {body:?}"
    );
    let mut expected = keys.clone();
    expected.sort();
    assert_eq!(
        stored_keys(&router, FEATURE, Some(benefit)).await,
        expected,
        "case \"the three documented keys of one benefit\": expected all three stored"
    );
}

#[tokio::test]
async fn every_key_of_one_request_names_the_same_benefit() {
    // Rows differing in how two keys disagree about the benefit they name: the
    // id, the kind, and an id that merely extends another's. The control rows
    // are two keys that DO name one benefit.
    let rows: Vec<(&str, Vec<String>, u16)> = vec![
        (
            "two attributes of one benefit",
            vec![
                benefit_key(BENEFITS[0], "mode", "prioritized"),
                benefit_key(BENEFITS[0], "ruleName", "Engineering"),
            ],
            200,
        ),
        (
            "the same attribute of two ids",
            vec![
                benefit_key("benefit/ri/AAA", "mode", "prioritized"),
                benefit_key("benefit/ri/BBB", "mode", "prioritized"),
            ],
            400,
        ),
        (
            "one id under both kinds",
            vec![
                benefit_key("benefit/ri/AAA", "mode", "prioritized"),
                benefit_key("benefit/sp/AAA", "mode", "prioritized"),
            ],
            400,
        ),
        (
            "an id that extends another",
            vec![
                benefit_key("benefit/ri/AAA", "ruleName", "Engineering"),
                benefit_key("benefit/ri/AAAB", "ruleName", "Engineering"),
            ],
            400,
        ),
        (
            "three keys, the last naming another benefit",
            vec![
                benefit_key(BENEFITS[0], "mode", "prioritized"),
                benefit_key(BENEFITS[0], "ruleName", "Engineering"),
                benefit_key(BENEFITS[2], "ruleName", "Engineering"),
            ],
            400,
        ),
    ];
    for (case, keys, expected) in rows {
        let (router, _engine) = emulator(ACCOUNT_ID);
        let (status, body) = update(&router, FEATURE, &keys).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected HTTP {expected} for {keys:?}, got {status} {body:?}"
        );
        if expected == 200 {
            let mut sorted = keys.clone();
            sorted.sort();
            assert_eq!(
                stored_keys(&router, FEATURE, Some(BENEFITS[0])).await,
                sorted,
                "case {case:?}: expected every key of the one benefit stored"
            );
            continue;
        }
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected the modeled refusal, got {body:?}"
        );
        let stated = message(&body);
        assert!(
            stated.contains("same Reserved Instance or Savings Plan"),
            "case {case:?}: the refusal states the rule, got {stated:?}"
        );
        for benefit in BENEFITS {
            assert_eq!(
                stored_keys(&router, FEATURE, Some(benefit)).await,
                Vec::<String>::new(),
                "case {case:?}: a refused request stores nothing under {benefit:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_key_outside_the_documented_form_is_refused() {
    // Each row is inside the modelled `PreferenceKey`
    // (`^[-a-zA-Z0-9_\/\*: ]+$`, 1..2148 characters), so the boundary validator
    // admits it and the handler is what judges the FORM.
    let rows: Vec<(&str, &str)> = vec![
        ("a key of no form at all", "sharing"),
        ("the benefit identifier alone", "benefit/ri/AAA"),
        ("the identifier and the sharing segment", "benefit/ri/AAA/sharing"),
        ("an attribute with no value", "benefit/ri/AAA/sharing/mode"),
        ("an empty value", "benefit/ri/AAA/sharing/mode/"),
        ("an empty attribute", "benefit/ri/AAA/sharing//prioritized"),
        ("an empty benefit id", "benefit/ri//sharing/mode/prioritized"),
        ("a kind the form does not admit", "benefit/RI/AAA/sharing/mode/prioritized"),
        (
            "a kind spelled out",
            "benefit/savingsplan/AAA/sharing/mode/prioritized",
        ),
        ("no benefit prefix", "ri/AAA/sharing/mode/prioritized"),
        (
            "a segment other than sharing",
            "benefit/ri/AAA/share/mode/prioritized",
        ),
        ("another feature's key form", "credit/1/status"),
    ];
    for (case, key) in rows {
        let (router, _engine) = emulator(ACCOUNT_ID);
        let (status, body) = update(&router, FEATURE, &[key.to_string()]).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException for {key:?}, got {status} {body:?}"
        );
        let stated = message(&body);
        for expected in [key, KEY_FORM] {
            assert!(
                stated.contains(expected),
                "case {case:?}: the refusal names {expected:?}, got {stated:?}"
            );
        }
        for benefit in BENEFITS {
            assert_eq!(
                stored_keys(&router, FEATURE, Some(benefit)).await,
                Vec::<String>::new(),
                "case {case:?}: a refused key stores nothing under {benefit:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_documented_value_of_twelve_digits_is_not_an_account() {
    // The form states what the last segment of a benefit key carries, so a value
    // that happens to be twelve digits is the Cost Category rule or ARN it names
    // — there is no account in it to resolve against the family, and the entry
    // reports none.
    let rows: Vec<(&str, String)> = vec![
        (
            "a rule name of twelve digits",
            benefit_key(BENEFITS[2], "ruleName", OUTSIDE_ACCOUNT_ID),
        ),
        (
            "a Cost Category ARN ending in twelve digits",
            benefit_key(
                BENEFITS[2],
                "costCategoryArn",
                &format!("arn:aws:ce::{OUTSIDE_ACCOUNT_ID}:costcategory/123456789012"),
            ),
        ),
        (
            "a sharing mode under an id of twelve digits",
            benefit_key("benefit/ri/123456789012", "mode", "restricted"),
        ),
    ];
    for (case, key) in rows {
        let (router, _engine) = emulator(ACCOUNT_ID);
        let (status, body) = update(&router, FEATURE, std::slice::from_ref(&key)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the documented key stored, got {status} {body:?}"
        );
        let benefit = key
            .split('/')
            .take(3)
            .collect::<Vec<&str>>()
            .join("/");
        assert_eq!(
            stored(&router, FEATURE, Some(&benefit)).await,
            vec![(key.clone(), None)],
            "case {case:?}: expected the key read back reporting no account"
        );
    }

    // The control: under a feature whose key space the model leaves to the
    // caller, a trailing 12-digit segment IS an account and is still resolved
    // against the consolidated billing family.
    let (router, _engine) = emulator(ACCOUNT_ID);
    let key = format!("account/{OUTSIDE_ACCOUNT_ID}");
    let (status, body) = update(&router, "CREDIT_SHARING", std::slice::from_ref(&key)).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (403, "AccessDeniedException"),
        "case \"an account-list key outside the family\": expected the refusal, \
         got {status} {body:?}"
    );
    assert_eq!(
        message(&body),
        format!("Account {OUTSIDE_ACCOUNT_ID} is not a member of this consolidated billing family"),
        "case \"an account-list key outside the family\": expected the account named, got {:?}",
        message(&body)
    );
}
