// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the `ModifierPercentage` member's documented rounding rule
//! ACROSS THE WHOLE RANGE the member admits, driven over the service's real
//! `restJson1` wire through [`MultiServiceRouter::dispatch`].
//!
//! RULE under test: a stored `ModifierPercentage` is the entry rounded to the nearest
//! 2 decimal places (the member's own documentation), which for a finite entry is
//! always another finite value of the same magnitude — the member is modelled `double`
//! with `@range(min: 0)` and NO maximum
//! (`smithy_query(query="shape",shape="ModifierPercentage")`), so an entry of any
//! finite magnitude the type holds is inside the modelled range, and an entry too
//! large for the rounding arithmetic to scale is already its own value at that
//! precision. The rule holds on the create path and on the update path alike, and both
//! readers of the member report what was stored.
//!
//! The rows differ along MAGNITUDE — the axis the unbounded range generalises over:
//! below a hundredth, the ordinary percentages, past the published 100, past the
//! magnitude where consecutive `f64` values are more than a hundredth apart, past the
//! magnitude where scaling by one hundred leaves the type's finite range, and the
//! largest `double` there is. Each row is read back through an independent
//! `ListPricingRules`, so an assertion passes only if the rounded value was persisted.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::{
    ComAmazonawsBillingconductorAwsbillingconductorState as BillingConductorState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// A live emulator holding only this service, with the emulated account designated the
/// organization's payer account (Billing Conductor's control plane is authorized for
/// the payer account alone; see `tests/all/payer_account_gate.rs`).
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        engine
            .state::<BillingConductorState>()
            .lock()
            .payer_account_id = Some(::engine::emulator_account_id().to_string());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send one request over the wire and return the status plus the parsed body.
    async fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let builder = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://billingconductor.us-east-1.amazonaws.com{path}"
            ))
            .header("host", "billingconductor.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/us-east-1/billingconductor/aws4_request, \
                 SignedHeaders=host, Signature=00",
            );
        let payload = Bytes::from(serde_json::to_vec(body).expect("serialize the body"));
        let response = self
            .router
            .dispatch(builder.body(payload).expect("build the request"))
            .await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// `CreatePricingRule` (`POST /create-pricing-rule`): the created rule's ARN.
    async fn create_rule(&self, name: &str, modifier_percentage: Option<f64>) -> String {
        let mut body = json!({
            "Name": name,
            "Scope": "GLOBAL",
            "Type": "MARKUP",
        });
        if let Some(modifier) = modifier_percentage {
            body["ModifierPercentage"] = json!(modifier);
        }
        let (status, parsed) = self.call("POST", "/create-pricing-rule", &body).await;
        assert_eq!(
            status, 200,
            "CreatePricingRule {body}: expected 200, got {status} with {parsed:?}"
        );
        parsed
            .get("Arn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// `UpdatePricingRule` (`PUT /update-pricing-rule`) setting just the modifier.
    async fn update_modifier(&self, arn: &str, modifier_percentage: f64) -> (u16, Value) {
        let body = json!({ "Arn": arn, "ModifierPercentage": modifier_percentage });
        self.call("PUT", "/update-pricing-rule", &body).await
    }

    /// The rule's persisted state, read through `ListPricingRules` — an INDEPENDENT
    /// read, so a verification cannot be satisfied by a handler echoing its request.
    async fn read_stored(&self, arn: &str) -> Value {
        let body = json!({ "Filters": { "Arns": [arn] } });
        let (status, parsed) = self.call("POST", "/list-pricing-rules", &body).await;
        assert_eq!(
            status, 200,
            "ListPricingRules for {arn}: expected 200, got {status} with {parsed:?}"
        );
        parsed
            .get("PricingRules")
            .and_then(Value::as_array)
            .and_then(|listed| {
                listed
                    .iter()
                    .find(|element| element.get("Arn").and_then(Value::as_str) == Some(arn))
                    .cloned()
            })
            .unwrap_or_else(|| panic!("ListPricingRules reported no rule {arn}"))
    }
}

/// One row of the magnitude table: the entry a request carries and the value a read of
/// the rule must report for it, worked out from "rounded to the nearest 2 decimal
/// places" alone.
struct MagnitudeCase {
    label: &'static str,
    requested: f64,
    stored: f64,
}

/// The rows: one per magnitude class of the unbounded `@range(min: 0)` the member is
/// modelled with.
fn magnitude_cases() -> Vec<MagnitudeCase> {
    vec![
        MagnitudeCase {
            label: "zero, the published lower bound of the range",
            requested: 0.0,
            stored: 0.0,
        },
        MagnitudeCase {
            label: "below half a hundredth, which rounds away",
            requested: 0.004,
            stored: 0.0,
        },
        MagnitudeCase {
            label: "an ordinary percentage with more precision than two places",
            requested: 12.3456,
            stored: 12.35,
        },
        MagnitudeCase {
            label: "past the published one hundred, which the range does not cap",
            requested: 250.567,
            stored: 250.57,
        },
        MagnitudeCase {
            label: "a million-fold percentage with a fraction to drop",
            requested: 1_234_567.891,
            stored: 1_234_567.89,
        },
        MagnitudeCase {
            label: "a magnitude the scaling still rounds, with no fraction to drop",
            requested: 1.0e13,
            stored: 1.0e13,
        },
        MagnitudeCase {
            label: "past where consecutive doubles are more than a hundredth apart",
            requested: 1.0e14,
            stored: 1.0e14,
        },
        MagnitudeCase {
            label: "just inside the magnitude a hundred-fold scaling still holds",
            requested: 1.0e306,
            stored: 1.0e306,
        },
        MagnitudeCase {
            label: "past the magnitude a hundred-fold scaling can represent",
            requested: 1.0e307,
            stored: 1.0e307,
        },
        MagnitudeCase {
            label: "the largest double there is",
            requested: f64::MAX,
            stored: f64::MAX,
        },
    ]
}

/// Two modifier percentages are the same value: a `double` travels as JSON, so the
/// comparison is relative — one tolerance that spans every magnitude the unbounded
/// member admits, and far below the two decimal places it is rounded to.
fn same_percentage(expected: f64, actual: f64) -> bool {
    (expected - actual).abs() <= 1e-9 * expected.abs().max(1.0)
}

/// The modifier a response or a listing element reports (absent, or a non-number such
/// as the JSON `null` a non-finite double serializes as, reads as `None`).
fn modifier(body: &Value) -> Option<f64> {
    body.get("ModifierPercentage").and_then(Value::as_f64)
}

/// Assert one row's reported modifier.
fn assert_modifier(case: &MagnitudeCase, where_read: &str, reported: &Value) {
    let actual = modifier(reported);
    assert!(
        actual.is_some_and(f64::is_finite),
        "case {:?} in {where_read}: expected the finite ModifierPercentage {} for a \
         requested {}, got {actual:?}",
        case.label,
        case.stored,
        case.requested
    );
    let actual = actual.unwrap_or(f64::NAN);
    assert!(
        same_percentage(case.stored, actual),
        "case {:?} in {where_read}: expected ModifierPercentage {} for a requested {}, \
         got {actual}",
        case.label,
        case.stored,
        case.requested
    );
}

#[tokio::test]
async fn create_stores_the_modifier_rounded_at_every_magnitude() {
    let em = Emulator::new();
    for (index, case) in magnitude_cases().iter().enumerate() {
        let arn = em
            .create_rule(&format!("create-magnitude-{index}"), Some(case.requested))
            .await;
        assert_modifier(case, "state after the create", &em.read_stored(&arn).await);
    }
}

#[tokio::test]
async fn update_stores_the_modifier_rounded_at_every_magnitude() {
    let em = Emulator::new();
    for (index, case) in magnitude_cases().iter().enumerate() {
        // The rule starts from an ordinary percentage, so each row's value arrives on
        // the update path rather than the create path.
        let arn = em
            .create_rule(&format!("update-magnitude-{index}"), Some(10.0))
            .await;
        let (status, body) = em.update_modifier(&arn, case.requested).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from UpdatePricingRule, got {status} with {body:?}",
            case.label
        );
        assert_modifier(case, "the update response", &body);
        assert_modifier(case, "state after the update", &em.read_stored(&arn).await);
    }
}

#[tokio::test]
async fn rounding_the_stored_modifier_again_changes_nothing() {
    // Rounding to a precision is idempotent: a value already AT that precision is its
    // own rounding, whatever its magnitude. So a rule updated with what a read of it
    // reported reports the same value again.
    let em = Emulator::new();
    for (index, case) in magnitude_cases().iter().enumerate() {
        let arn = em
            .create_rule(&format!("idempotent-magnitude-{index}"), Some(case.requested))
            .await;
        let once = modifier(&em.read_stored(&arn).await).unwrap_or(f64::NAN);
        let (status, body) = em.update_modifier(&arn, once).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from the re-update, got {status} with {body:?}",
            case.label
        );
        let twice = modifier(&em.read_stored(&arn).await).unwrap_or(f64::NAN);
        assert!(
            twice.to_bits() == once.to_bits(),
            "case {:?}: expected re-storing the reported {once} to report it unchanged, \
             got {twice}",
            case.label
        );
    }
}
