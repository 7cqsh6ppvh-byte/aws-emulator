// SPDX-License-Identifier: CC0-1.0

//! The billing features whose preferences are an organization-wide setting are
//! reachable only for an organization's management account — and the
//! organization is AWS Organizations' resource, so the standing the gate judges
//! by is reachable over the wire: a client calls
//! `Organizations:CreateOrganization`, which makes the calling account the
//! management account, and the preference plane of those features opens up
//! behind it.
//!
//! The rule: a fact another AWS service owns is read from THAT service's state
//! when the decision is made, so every request a real client can send to
//! establish it is enough to satisfy the gate, and nothing outside the process
//! has to reach into a struct. Only a cross-service suite can pin this — each
//! crate's own tests can only ever assert its own half.
//!
//! The rows vary what the rule generalises over: which gated feature is asked
//! for, which of the two preference operations asks, the feature set the
//! organization is created with (every value the model's `OrganizationFeatureSet`
//! declares, plus the request that omits the member), and — behind the opened
//! gate — the preference keys a write carries (count, key shape, value). The
//! features OUTSIDE the set are the control: they answer with or without an
//! organization. Behind the opened gate the suite also reads the history feature
//! whose record a sharing write appends to, which can hold nothing at all while
//! the writes it records are refused.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::BILLING_FEATURE_VALUES;
use service_com_amazonaws_billing_awsbilling::state::ORGANIZATION_SCOPED_FEATURES;
use service_com_amazonaws_organizations_awsorganizationsv20161128::ops::types::ORGANIZATION_FEATURE_SET_VALUES;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names `service`, which
/// is the routing key the front door reads. The signature is never checked: the
/// router here runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// Billing and Organizations mounted on ONE engine, as `core/router/src/lib.rs`
/// mounts them, over the state a freshly booted emulator holds: an account in no
/// organization.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_billing_awsbilling::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(engine),
    );
    router
}

/// Send one awsJson call and return its HTTP status and decoded body.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.us-east-1.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, decoded)
}

/// One Billing call, over its awsJson1_0 wire.
async fn billing(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "billing",
        "application/x-amz-json-1.0",
        &format!("AWSBilling.{operation}"),
        body,
    )
    .await
}

/// One Organizations call, over its awsJson1_1 wire.
async fn organizations(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "organizations",
        "application/x-amz-json-1.1",
        &format!("AWSOrganizationsV20161128.{operation}"),
        body,
    )
    .await
}

/// The `__type` an awsJson error body carries, without its namespace prefix.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` an awsJson error body carries, under either spelling.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The account every emulated service presents, and so the management account of
/// the organization `CreateOrganization` creates.
fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// The two public operations that gate a request on which features the caller
/// may reach.
const PREFERENCE_OPERATIONS: &[&str] = &["GetBillingPreferences", "UpdateBillingPreferences"];

/// The features the model marks read-only, which no write may name whatever the
/// caller's standing: "The history features (RI_SHARING_HISTORY and
/// CREDIT_SHARING_HISTORY) are read-only and cannot be updated"
/// (`UpdateBillingPreferences$feature` doc).
const HISTORY_FEATURES: &[&str] = &["CREDIT_SHARING_HISTORY", "RI_SHARING_HISTORY"];

/// The key a one-key write of a gated feature carries: every feature in
/// `ORGANIZATION_SCOPED_FEATURES` takes a feature-level key, so no row here has
/// to name a credit.
fn plain_key() -> &'static str {
    "sharing"
}

/// The feature whose preferences belong to ONE Reserved Instance or Savings
/// Plan, which a read has to name: "For `BENEFIT_LEVEL_SHARING`, this filter is
/// required. Specify exactly one value that identifies the Reserved Instance
/// (RI) or Savings Plan (SP), in the form `benefit/{ri|sp}/{benefitId}`"
/// (`smithy_query(query="shape", shape="GetBillingPreferencesRequest")`, member
/// `filters`).
const BENEFIT_FEATURE: &str = "BENEFIT_LEVEL_SHARING";

/// The benefit a read of [`BENEFIT_FEATURE`] names, in that documented form.
const BENEFIT_IDENTIFIER: &str = "benefit/sp/AAA";

/// `GetBillingPreferences` for one feature, satisfying the modelled per-feature
/// filter rule so each row is about the access gate.
fn get_body(feature: &str) -> Value {
    if feature == BENEFIT_FEATURE {
        return json!({
            "features": [feature],
            "filters": [{ "name": "PREFERENCE_KEY", "value": [BENEFIT_IDENTIFIER] }],
        });
    }
    json!({ "features": [feature] })
}

/// The body `operation` sends for `feature`.
fn preference_body(operation: &str, feature: &str) -> Value {
    if operation == "GetBillingPreferences" {
        get_body(feature)
    } else {
        json!({
            "feature": feature,
            "billingPreferencesPerKey": [{ "key": plain_key(), "value": "ENABLED" }],
        })
    }
}

/// The key/value pairs a write carries, varying what the rule generalises over:
/// one key, several keys, an account-list key (whose trailing segment is an
/// account of the caller's billing family) and both `PreferenceValue` values.
/// Source: `smithy_query(query="shape", shape="BillingPreferenceForKey")` for
/// the key pattern and the value enum.
fn write_rows() -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    vec![
        (
            "one feature-level key",
            vec![("sharing".to_string(), "ENABLED")],
        ),
        (
            "three keys in one request",
            vec![
                ("key/0".to_string(), "ENABLED"),
                ("key/1".to_string(), "DISABLED"),
                ("key/2".to_string(), "ENABLED"),
            ],
        ),
        (
            "an account-list key",
            vec![(format!("sharing/{}", account_id()), "DISABLED")],
        ),
        (
            "the same key moved back",
            vec![("sharing".to_string(), "DISABLED")],
        ),
    ]
}

/// The `(key, value)` pairs `GetBillingPreferences` reports for one feature,
/// walking every page so the assertion is about the whole plane.
async fn reported(router: &MultiServiceRouter, feature: &str) -> Vec<(String, String)> {
    let mut request = get_body(feature);
    let mut entries = Vec::new();
    // A ceiling on the pages one walk may take, so a walk that fails to make
    // progress fails the test instead of running forever.
    for _ in 0..64 {
        let (status, page) = billing(router, "GetBillingPreferences", &request).await;
        assert_eq!(
            status, 200,
            "case {feature:?}: the read of a reachable feature answers, got {status} {page:?}"
        );
        for entry in page["billingPreferences"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
        {
            entries.push((
                entry["key"].as_str().unwrap_or_default().to_string(),
                entry["value"].as_str().unwrap_or_default().to_string(),
            ));
        }
        match page["nextToken"].as_str() {
            None => return entries,
            Some(token) => request["nextToken"] = json!(token),
        }
    }
    panic!("case {feature:?}: the paginated read never ran out of pages");
}

#[tokio::test]
async fn the_organization_wide_features_are_refused_until_an_organization_exists() {
    // Every gated feature, both operations, over the state a freshly booted
    // emulator holds. The refusal is the modelled `AccessDeniedException` and it
    // names the feature the decision was made from, so one gated feature's
    // refusal is not another's.
    let router = build_router();
    for feature in ORGANIZATION_SCOPED_FEATURES {
        for operation in PREFERENCE_OPERATIONS {
            let case = format!("{operation} on {feature} with no organization");
            let (status, got) = billing(&router, operation, &preference_body(operation, feature))
                .await;
            assert_eq!(
                (status, error_code(&got).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?}: expected 403 AccessDeniedException, got {status} {got:?}"
            );
            let stated = message(&got);
            for part in [*feature, account_id()] {
                assert!(
                    stated.contains(part),
                    "case {case:?}: the refusal is built from {part:?}, got {stated:?}"
                );
            }
        }
    }

    // The control: every feature outside the set is the account's own, so it
    // answers in exactly the same world.
    for feature in BILLING_FEATURE_VALUES {
        if ORGANIZATION_SCOPED_FEATURES.contains(feature) {
            continue;
        }
        let (status, got) = billing(&router, "GetBillingPreferences", &get_body(feature)).await;
        assert_eq!(
            status, 200,
            "case {feature:?}: a feature outside the set answers with no organization, \
             got {status} {got:?}"
        );
    }
}

#[tokio::test]
async fn creating_an_organization_over_the_wire_opens_the_organization_wide_features() {
    // The feature sets a client can ask for: every value the model declares
    // (source: `ORGANIZATION_FEATURE_SET_VALUES`, the model's
    // `OrganizationFeatureSet` enum), plus the request that omits the member and
    // takes the operation's documented default. The management account of the
    // organization is the calling account in each, so the gate must open in each.
    let mut feature_sets: Vec<Option<&str>> = vec![None];
    feature_sets.extend(ORGANIZATION_FEATURE_SET_VALUES.iter().copied().map(Some));

    for feature_set in feature_sets {
        let world = format!("featureSet {feature_set:?}");
        let router = build_router();

        // The one request that establishes the fact, sent by a client that
        // speaks only HTTP.
        let request = match feature_set {
            None => json!({}),
            Some(value) => json!({ "FeatureSet": value }),
        };
        let (status, created) = organizations(&router, "CreateOrganization", &request).await;
        assert_eq!(
            status, 200,
            "case {world:?}: expected the organization to be created, got {status} {created:?}"
        );
        assert_eq!(
            created["Organization"]["MasterAccountId"].as_str(),
            Some(account_id()),
            "case {world:?}: the calling account manages the new organization, got {created:?}"
        );

        for feature in ORGANIZATION_SCOPED_FEATURES {
            // A history feature stays read-only behind the opened gate: the gate
            // decides reachability, not what a write may do.
            if HISTORY_FEATURES.contains(feature) {
                let (status, refused) = billing(
                    &router,
                    "UpdateBillingPreferences",
                    &preference_body("UpdateBillingPreferences", feature),
                )
                .await;
                assert_eq!(
                    (status, error_code(&refused).as_str()),
                    (400, "ValidationException"),
                    "case {world:?}, {feature}: a read-only feature is refused for being \
                     read-only, got {status} {refused:?}"
                );
                continue;
            }

            // Every write row, against a feature that was refused outright a
            // moment ago: each one is served, and the whole plane reads back as
            // the writes left it — a key a later request did not name keeps its
            // value, and one it did moves.
            let mut expected: Vec<(String, String)> = Vec::new();
            for (what, pairs) in write_rows() {
                let case = format!("{world}, {feature}, {what}");
                let keys: Vec<Value> = pairs
                    .iter()
                    .map(|(key, value)| json!({ "key": key, "value": value }))
                    .collect();
                let (status, written) = billing(
                    &router,
                    "UpdateBillingPreferences",
                    &json!({ "feature": feature, "billingPreferencesPerKey": keys }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the write to be served, got {status} {written:?}"
                );
                for (key, value) in pairs {
                    expected.retain(|(stored, _)| stored != &key);
                    expected.push((key, value.to_string()));
                }
                expected.sort();

                let got = reported(&router, feature).await;
                assert_eq!(
                    got, expected,
                    "case {case:?}: the stored preferences read back, got {got:?}"
                );
            }
        }

        // The history feature records the changes to the feature behind it, so
        // the writes above — the first of which was refused before the
        // organization existed — are now a sequence a client can read. Source:
        // `BillingPreferenceSummary$billingPeriod`, "Populated only for the
        // history features".
        let (status, history) =
            billing(&router, "GetBillingPreferences", &get_body("RI_SHARING_HISTORY")).await;
        let entries = history["billingPreferences"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            (status, entries.is_empty()),
            (200, false),
            "case {world:?}: the sharing writes are recorded as history, got {status} {history:?}"
        );
        for entry in &entries {
            assert_eq!(
                entry["feature"].as_str(),
                Some("RI_SHARING_HISTORY"),
                "case {world:?}: every history entry reports its own feature, got {entry:?}"
            );
            assert!(
                entry["billingPeriod"]["year"].is_number()
                    && entry["billingPeriod"]["month"].is_number(),
                "case {world:?}: a history entry carries the billing period of the change, \
                 got {entry:?}"
            );
        }
    }
}
