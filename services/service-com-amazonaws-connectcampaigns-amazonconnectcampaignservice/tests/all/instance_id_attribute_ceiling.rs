// SPDX-License-Identifier: CC0-1.0

//! The ceiling this service's persistence layer admits for the attribute it keys an Amazon
//! Connect instance's records by, end to end over HTTP.
//!
//! An Amazon Connect instance id is the 36-character identifier Amazon Connect mints, and
//! that layer admits nothing longer under the attribute: an id past the ceiling is weighed
//! and refused BEFORE any instance, record or configuration is resolved, so it is answered
//! as the fault of the REQUEST it is — the modelled `ValidationException` (HTTP 400) with
//! that layer's data-validation sentence — and never as a resource that is absent. The
//! ceiling is narrower than what the model declares for the id (`InstanceId` len 0..256,
//! pattern `^[a-zA-Z0-9_\-.]*$`, from
//! `smithy_query(query="shape", shape="InstanceId")`), which the request walk weighs first,
//! so an id past the MODELLED bound keeps the walk's own clause.
//!
//! Driven over a TABLE whose rows differ along what the rule generalises over: every
//! operation of this service whose request carries a `connectInstanceId` — in a path label,
//! in the create's body and in the listing's filter — crossed with the id's length on both
//! sides of the ceiling, and with the length counted in codepoints rather than in the bytes
//! an id encodes to.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::state::{
    attribute_length_out_of_range_message, instance_id_attribute_refusal, INSTANCE_ID_ATTRIBUTE,
    INSTANCE_ID_ATTRIBUTE_RANGE,
};

use super::common::{call, reach_the_due_instant, router, Answer, Harness, KEY_ARN};

/// The region every case here signs for; nothing the ceiling decides is region-dependent,
/// so one is enough.
const REGION: &str = "us-east-1";

/// The sentence the persistence layer refuses an attribute it cannot hold with, written out
/// here rather than read back out of the implementation so this suite pins the wording.
/// `{attribute}`, `{min}` and `{max}` are where its only variable parts go — the offending
/// attribute's name and the range it admits.
const DATA_VALIDATION_WORDING: &str =
    "Invalid parameter.DataValidationException:ql.itemdb.schema.DataValidationException: \
     attribute {attribute}: length (codepoints) out of range: does not conform to {min}..{max}";

/// The modelled clause the request walk answers a value outside a member's declared
/// `@length` with, which an id past the MODELLED bound keeps. `{max}` is that bound.
const MODELLED_LENGTH_WORDING: &str =
    "1 validation error detected: Value at 'connectInstanceId' failed to satisfy constraint: \
     Member must have length less than or equal to {max}";

/// The shape every refusal of both classes is named by.
const VALIDATION_SHAPE: &str = "ValidationException";

/// `DATA_VALIDATION_WORDING` for `attribute` and the range it admits.
fn worded(attribute: &str, min: usize, max: usize) -> String {
    DATA_VALIDATION_WORDING
        .replace("{attribute}", attribute)
        .replace("{min}", &min.to_string())
        .replace("{max}", &max.to_string())
}

/// The sentence this service's INSTANCE_ID attribute is refused with.
fn instance_id_sentence() -> String {
    let (min, max) = INSTANCE_ID_ATTRIBUTE_RANGE;
    worded(INSTANCE_ID_ATTRIBUTE, min, max)
}

/// The longest id the attribute admits.
fn ceiling() -> usize {
    INSTANCE_ID_ATTRIBUTE_RANGE.1
}

/// `InstanceId`'s modelled `@length` maximum, which the request walk weighs before this
/// service's own layer is reached (`smithy_query(query="shape", shape="InstanceId")`).
const MODELLED_MAX_LENGTH: usize = 256;

/// One operation of this service whose request carries a `connectInstanceId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// `PUT /connect-instance/{connectInstanceId}/onboarding`.
    StartOnboarding,
    /// `GET /connect-instance/{connectInstanceId}/onboarding`.
    ReadOnboarding,
    /// `DELETE /connect-instance/{connectInstanceId}/onboarding`.
    DeleteOnboarding,
    /// `GET /connect-instance/{connectInstanceId}/config`.
    ReadConfig,
    /// `DELETE /connect-instance/{connectInstanceId}/config`.
    DeleteConfig,
    /// `PUT /campaigns`, which carries the id in its BODY.
    CreateCampaign,
    /// `POST /campaigns-summary`, which carries the id in a FILTER.
    ListCampaigns,
}

/// Every operation of this service that carries a `connectInstanceId`, so the rule below is
/// about the service and not about one operation.
const EVERY_OP: [Op; 7] = [
    Op::StartOnboarding,
    Op::ReadOnboarding,
    Op::DeleteOnboarding,
    Op::ReadConfig,
    Op::DeleteConfig,
    Op::CreateCampaign,
    Op::ListCampaigns,
];

/// A `CreateCampaign` body for `instance`: every member the model marks required, and
/// nothing else.
fn create_body(name: &str, instance: &str) -> Value {
    json!({
        "name": name,
        "connectInstanceId": instance,
        "dialerConfig": {"progressiveDialerConfig": {"bandwidthAllocation": 0.5}},
        "outboundCallConfig": {"connectContactFlowId": "flow-1"},
    })
}

/// Send `op` for `instance` and report what came back.
async fn send(harness: &Harness, op: Op, instance: &str) -> Answer {
    let onboarding = format!("/connect-instance/{instance}/onboarding");
    let config = format!("/connect-instance/{instance}/config");
    match op {
        Op::StartOnboarding => {
            call(
                harness,
                REGION,
                "PUT",
                &onboarding,
                &json!({"encryptionConfig": {
                    "enabled": true,
                    "encryptionType": "KMS",
                    "keyArn": KEY_ARN,
                }}),
            )
            .await
        }
        Op::ReadOnboarding => call(harness, REGION, "GET", &onboarding, &Value::Null).await,
        Op::DeleteOnboarding => call(harness, REGION, "DELETE", &onboarding, &Value::Null).await,
        Op::ReadConfig => call(harness, REGION, "GET", &config, &Value::Null).await,
        Op::DeleteConfig => call(harness, REGION, "DELETE", &config, &Value::Null).await,
        Op::CreateCampaign => {
            call(
                harness,
                REGION,
                "PUT",
                "/campaigns",
                &create_body("ceiling-campaign", instance),
            )
            .await
        }
        Op::ListCampaigns => {
            call(
                harness,
                REGION,
                "POST",
                "/campaigns-summary",
                &json!({"filters": {"instanceIdFilter": {"value": instance, "operator": "Eq"}}}),
            )
            .await
        }
    }
}

/// Ids past the ceiling, spanning how far past it they go and which characters the id is
/// built from — one codepoint over, a doubled ceiling, and the MODELLED length maximum,
/// which the walk admits and this layer does not.
fn ids_past_the_ceiling() -> Vec<(String, String)> {
    vec![
        (
            "one codepoint past the ceiling".to_string(),
            "i".repeat(ceiling() + 1),
        ),
        (
            "the uuid form with one character appended".to_string(),
            format!("{}-x", "1b4d2c7e-0a55-4f81-9d2c-7e0a554f8100"),
        ),
        (
            "twice the ceiling, every admitted punctuation in it".to_string(),
            format!("{}{}", "a.b_c-D9".repeat(9), "z"),
        ),
        (
            "the modelled length maximum".to_string(),
            "m".repeat(MODELLED_MAX_LENGTH),
        ),
    ]
}

/// Ids the attribute admits, spanning its range: one character, the uuid form Amazon
/// Connect mints, and the ceiling itself. (An empty id, which the range's minimum admits,
/// is not among them: an empty path label routes to no operation at all.)
fn ids_within_the_ceiling() -> Vec<(&'static str, String)> {
    vec![
        ("one character", "q".to_string()),
        (
            "the uuid form Amazon Connect mints",
            "1b4d2c7e-0a55-4f81-9d2c-7e0a554f8100".to_string(),
        ),
        ("the ceiling itself", "z".repeat(ceiling())),
    ]
}

#[tokio::test]
async fn every_operation_refuses_an_instance_id_the_store_cannot_hold() {
    for op in EVERY_OP {
        for (length_case, instance) in ids_past_the_ceiling() {
            let case = format!("{op:?}, {length_case}");
            let harness = router();
            // The account HOLDS this instance, so nothing below is the registry's answer:
            // the refusal is weighed before the instance is resolved at all.
            harness.register_connect_instance(REGION, &instance);

            let refused = send(&harness, op, &instance).await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400 for an id the store cannot hold, got {} {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code, VALIDATION_SHAPE,
                "case {case:?}: expected {VALIDATION_SHAPE}, got {:?}",
                refused.error_code
            );
            assert_eq!(
                refused.message(),
                instance_id_sentence(),
                "case {case:?}: expected {:?}, got {}",
                instance_id_sentence(),
                refused.body
            );
            // The sentence above is the whole message, so nothing of the request reached
            // it; stated again because the id is exactly what a refusal of this class must
            // not echo back.
            assert!(
                !refused.message().contains(instance.as_str()),
                "case {case:?}: the sentence echoes no value from the request, got {}",
                refused.body
            );
        }
    }
}

#[tokio::test]
async fn an_id_within_the_ceiling_is_answered_by_the_operation_s_own_lookup() {
    // The other side of the same rule: an id the attribute admits is handed on, so what the
    // caller gets back is the operation's own outcome and never the sentence above.
    for (id_case, instance) in ids_within_the_ceiling() {
        let harness = router();
        harness.register_connect_instance(REGION, &instance);

        // An instance the account holds is onboarded, its job reported, a campaign created
        // for it and the listing filtered by it — four of the operations, each answered.
        for op in [
            Op::StartOnboarding,
            Op::ReadOnboarding,
            Op::CreateCampaign,
            Op::ListCampaigns,
        ] {
            let case = format!("{op:?}, {id_case}");
            let served = send(&harness, op, &instance).await;
            assert_eq!(
                served.status, 200,
                "case {case:?}: expected the call to be served, got {} {}",
                served.status, served.body
            );
        }

        // The configuration exists once the clock has finished the job it owes, which the
        // record's own due instant decides — nothing here waits for it.
        reach_the_due_instant(&harness, &instance);
        let case = format!("{:?}, {id_case}", Op::ReadConfig);
        let served = send(&harness, Op::ReadConfig, &instance).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the configuration to be reported, got {} {}",
            served.status, served.body
        );

        // The two deletes answer the state they find: the instance still owns a campaign,
        // so its configuration stays, and a job that has not failed is not deletable —
        // both of them the operation's own outcome rather than a refused attribute.
        for op in [Op::DeleteConfig, Op::DeleteOnboarding] {
            let case = format!("{op:?}, {id_case}");
            let answered = send(&harness, op, &instance).await;
            assert_eq!(
                answered.status, 409,
                "case {case:?}: expected the state conflict the stored record is owed, \
                 got {} {}",
                answered.status, answered.body
            );
            assert_ne!(
                answered.message(),
                instance_id_sentence(),
                "case {case:?}: an id the attribute admits is never refused for its \
                 length, got {}",
                answered.body
            );
        }
    }
}

#[tokio::test]
async fn an_id_past_the_modelled_bound_keeps_the_walk_s_own_clause() {
    // The ceiling is this service's, weighed after the walk's: an id past the MODELLED
    // length maximum never becomes an input at all, so it is answered with the clause the
    // walk words for that bound — in a path label and in the create's body alike.
    let instance = "x".repeat(MODELLED_MAX_LENGTH + 1);
    let expected = MODELLED_LENGTH_WORDING.replace("{max}", &MODELLED_MAX_LENGTH.to_string());
    for op in [Op::StartOnboarding, Op::CreateCampaign] {
        let case = format!("{op:?}, one character past the modelled maximum");
        let harness = router();
        harness.register_connect_instance(REGION, &instance);

        let refused = send(&harness, op, &instance).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.message(),
            expected,
            "case {case:?}: expected the walk's own clause {expected:?}, got {}",
            refused.body
        );
    }
}

#[test]
fn the_ceiling_counts_codepoints_and_not_bytes() {
    // "length (codepoints)" is what the sentence states, so an id is weighed by how many
    // codepoints it has and not by how many bytes they encode to. Reached through the
    // crate's own weighing, because `InstanceId`'s pattern admits no character past ASCII,
    // so no such id reaches a handler over the wire.
    let rows: Vec<(&str, String, bool)> = vec![
        ("the empty id the range minimum admits", String::new(), false),
        ("ascii at the ceiling", "a".repeat(ceiling()), false),
        ("ascii one past the ceiling", "a".repeat(ceiling() + 1), true),
        (
            "two-byte codepoints at the ceiling",
            "é".repeat(ceiling()),
            false,
        ),
        (
            "two-byte codepoints one past the ceiling",
            "é".repeat(ceiling() + 1),
            true,
        ),
        (
            "three-byte codepoints at the ceiling",
            "日".repeat(ceiling()),
            false,
        ),
        (
            "four-byte codepoints at the ceiling",
            "𝄞".repeat(ceiling()),
            false,
        ),
    ];
    for (case, id, refused) in rows {
        let answer = instance_id_attribute_refusal(&id);
        assert_eq!(
            answer.is_some(),
            refused,
            "case {case:?}: {} codepoints in {} bytes, got {answer:?}",
            id.chars().count(),
            id.len()
        );
        if let Some(message) = answer {
            assert_eq!(
                message,
                instance_id_sentence(),
                "case {case:?}: expected {:?}, got {message:?}",
                instance_id_sentence()
            );
        }
    }
}

#[test]
fn the_data_validation_sentence_is_fixed_around_the_attribute_and_its_range() {
    // The wording as a TEMPLATE and not as one refusal's text: attributes and ranges this
    // suite's requests never reach, so the fixed text is pinned around both of its variable
    // parts.
    for (case, attribute, min, max) in [
        (
            "this service's instance attribute",
            INSTANCE_ID_ATTRIBUTE,
            INSTANCE_ID_ATTRIBUTE_RANGE.0,
            INSTANCE_ID_ATTRIBUTE_RANGE.1,
        ),
        ("another attribute and range", "CAMPAIGN_ID", 1, 256),
        ("a single-valued range", "ACCOUNT_ID", 12, 12),
    ] {
        assert_eq!(
            attribute_length_out_of_range_message(attribute, min, max),
            worded(attribute, min, max),
            "case {case:?}: expected {:?}, got {:?}",
            worded(attribute, min, max),
            attribute_length_out_of_range_message(attribute, min, max)
        );
    }
    assert_eq!(
        INSTANCE_ID_ATTRIBUTE_RANGE,
        (0, 36),
        "case \"the attribute's range\": expected the 36-codepoint ceiling the service's \
         persistence layer admits, got {INSTANCE_ID_ATTRIBUTE_RANGE:?}"
    );
}
