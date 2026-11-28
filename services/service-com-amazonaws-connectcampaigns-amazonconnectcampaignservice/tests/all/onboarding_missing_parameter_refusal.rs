// SPDX-License-Identifier: CC0-1.0

//! Two rules about how this service REFUSES a request, over the onboarding plane and the
//! planes beside it, end to end over HTTP:
//!
//! * a parameter a request MUST name for the request it carries, and does not, is refused
//!   with the service's missing-parameter sentence — fixed text around the NAME of that
//!   parameter and nothing else, so neither the resource the call addresses nor the value
//!   that made the parameter required is echoed back. `EncryptionConfig`'s own
//!   documentation is where that requirement comes from for the onboarding plane: "If
//!   enabled, a KMS key id needs to be provided"
//!   (`smithy_query(query="shape", shape="EncryptionConfig")`), a rule the shape itself
//!   cannot state;
//! * every refusal this service answers NAMES the error type of the LAYER that refused it:
//!   a value the weighing layer refused carries the modelled error shape's name, while a
//!   member the request does not carry never became the operation's input, so the layer that
//!   READS a request answers it with its own error type and no payload at all.
//!
//! Each case drives a real request through the router the production entrypoint serves, so
//! the wire protocol, the modelled constraints, the handlers and the response layers are
//! exercised together.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::state::{
    missing_required_parameter_message, TAG_BAD_REQUEST_CODE,
};

use super::common::{call, reach_the_due_instant, router, Answer, Harness, KEY_ARN, READING_LAYER_CODE};

/// The region every case here signs for; nothing either rule depends on is
/// region-dependent, so one is enough.
const REGION: &str = "us-east-1";

/// The sentence a request that leaves out a parameter it must name is refused with, written
/// out here rather than read back out of the implementation so this suite pins the wording.
/// `{parameter}` is where the name of the absent parameter goes — the only part of it that
/// varies.
const MISSING_PARAMETER_WORDING: &str = "Missing required parameter {parameter}.";

/// The parameter an onboarding start leaves out when its encryption is `enabled` and it
/// carries no usable key: `EncryptionConfig$keyArn`, as this service's API spells a
/// parameter name.
const KEY_ARN_PARAMETER: &str = "KeyArn";

/// `MISSING_PARAMETER_WORDING` naming `parameter`.
fn worded(parameter: &str) -> String {
    MISSING_PARAMETER_WORDING.replace("{parameter}", parameter)
}

/// `StartInstanceOnboardingJob` for `instance` with `encryption_config`, exactly as sent.
async fn start(harness: &Harness, instance: &str, encryption_config: &Value) -> Answer {
    call(
        harness,
        REGION,
        "PUT",
        &format!("/connect-instance/{instance}/onboarding"),
        &json!({"encryptionConfig": encryption_config}),
    )
    .await
}

/// The `encryptionConfig` values that enable encryption without naming a usable key: the
/// member absent, the member absent with the one supported `encryptionType` named, and the
/// member present but empty.
fn configs_without_a_key() -> Vec<(&'static str, Value)> {
    vec![
        ("no key at all", json!({"enabled": true})),
        (
            "no key, the supported type named",
            json!({"enabled": true, "encryptionType": "KMS"}),
        ),
        ("an empty key", json!({"enabled": true, "keyArn": ""})),
    ]
}

/// Instance ids spanning what `InstanceId` admits (len 0..256, pattern
/// `^[a-zA-Z0-9_\-.]*$`, from `smithy_query(query="operation",
/// operation="StartInstanceOnboardingJob")`): the uuid form Amazon Connect mints, the
/// shortest id, every admitted punctuation, and the length maximum.
fn instance_ids() -> Vec<(&'static str, String)> {
    vec![
        (
            "the uuid form",
            "2f1c7a04-5d93-4e18-9b26-7c05a3e41f88".to_string(),
        ),
        ("one character", "a".to_string()),
        ("every admitted punctuation", "a.b_c-D9".to_string()),
        ("256 characters (the length maximum)", "i".repeat(256)),
    ]
}

#[tokio::test]
async fn a_start_without_the_key_its_enabled_encryption_needs_names_only_that_parameter() {
    for (config_case, config) in configs_without_a_key() {
        for (id_case, instance) in instance_ids() {
            let case = format!("{config_case}, {id_case}");
            let harness = router();
            harness.register_connect_instance(REGION, &instance);

            let refused = start(&harness, &instance, &config).await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400, got {} {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code, "ValidationException",
                "case {case:?}: expected ValidationException, got {:?}",
                refused.error_code
            );
            assert_eq!(
                refused.message(),
                worded(KEY_ARN_PARAMETER),
                "case {case:?}: expected {:?}, got {}",
                worded(KEY_ARN_PARAMETER),
                refused.body
            );
            // The equality above is already the whole sentence, so nothing the request
            // carried reached it; stated again for the ids long enough that a fragment of
            // one could not be ordinary prose.
            if instance.len() >= 8 {
                assert!(
                    !refused.message().contains(instance.as_str()),
                    "case {case:?}: the sentence names no value from the request, got {}",
                    refused.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_start_that_names_its_key_is_not_refused_for_a_missing_parameter() {
    // The other side of the same requirement: a request that names the key, and one whose
    // encryption is disabled so no key is required of it, are served.
    let rows: Vec<(&str, Value)> = vec![
        (
            "enabled with a key",
            json!({"enabled": true, "encryptionType": "KMS", "keyArn": KEY_ARN}),
        ),
        ("disabled with no key", json!({"enabled": false})),
    ];
    for (case, config) in rows {
        let harness = router();
        let instance = "missing-parameter-accepted";
        harness.register_connect_instance(REGION, instance);

        let answer = start(&harness, instance, &config).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the start to be served, got {} {}",
            answer.status, answer.body
        );
        assert!(
            answer.error_type.is_empty(),
            "case {case:?}: a served answer names no error shape, got {:?}",
            answer.error_type
        );
    }
}

#[test]
fn the_missing_parameter_sentence_is_fixed_around_the_parameter_name() {
    // The crate's one wording for this class, over parameter names from this service's own
    // model as its API spells them (`smithy_query(query="operation")` on the operations that
    // declare them) — including ones this suite's requests never reach, so the sentence is
    // pinned as a template and not as one refusal's text.
    for (case, parameter) in [
        ("the onboarding key", KEY_ARN_PARAMETER),
        ("the instance id", "ConnectInstanceId"),
        ("the encryption type", "EncryptionType"),
        ("a campaign's name", "Name"),
    ] {
        assert_eq!(
            missing_required_parameter_message(parameter),
            worded(parameter),
            "case {case:?}: expected {:?}, got {:?}",
            worded(parameter),
            missing_required_parameter_message(parameter)
        );
    }
}

/// One refused exchange of this service's modelled front door, with the error shape it is
/// owed.
struct Refusal {
    case: &'static str,
    shape: &'static str,
    answer: Answer,
}

/// A refusal of each class this service answers: raised by a handler on the request's own
/// content, raised by the layer that READS a request, raised by the layer that WEIGHS the
/// values it read, raised on state the request addresses, and raised by an operation on
/// another plane — so the rule below is about the service and not about one operation or one
/// layer.
async fn refusals() -> Vec<Refusal> {
    let mut refused = Vec::new();

    let harness = router();
    let instance = "errortype-missing-key";
    harness.register_connect_instance(REGION, instance);
    refused.push(Refusal {
        case: "the missing-parameter refusal a handler raises",
        shape: "ValidationException",
        answer: start(&harness, instance, &json!({"enabled": true})).await,
    });

    let harness = router();
    refused.push(Refusal {
        case: "a value outside its bound, refused by the layer that weighs one",
        shape: "ValidationException",
        answer: call(
            &harness,
            REGION,
            "POST",
            "/campaigns-summary",
            &json!({"maxResults": 0}),
        )
        .await,
    });

    let harness = router();
    refused.push(Refusal {
        case: "a required member the request does not carry",
        shape: READING_LAYER_CODE,
        answer: call(
            &harness,
            REGION,
            "PUT",
            "/connect-instance/errortype-no-config/onboarding",
            &json!({}),
        )
        .await,
    });

    let harness = router();
    refused.push(Refusal {
        case: "an instance the account does not hold",
        shape: "ResourceNotFoundException",
        answer: start(
            &harness,
            "errortype-absent-instance",
            &json!({"enabled": false}),
        )
        .await,
    });

    let harness = router();
    let instance = "errortype-onboarded";
    harness.register_connect_instance(REGION, instance);
    let served = start(&harness, instance, &json!({"enabled": false})).await;
    assert_eq!(
        served.status, 200,
        "case \"an instance whose onboarding job has finished\": the fixture start was \
         refused with {} {}",
        served.status, served.body
    );
    reach_the_due_instant(&harness, instance);
    refused.push(Refusal {
        case: "an instance whose onboarding job has finished",
        shape: "ConflictException",
        answer: start(&harness, instance, &json!({"enabled": false})).await,
    });

    let harness = router();
    refused.push(Refusal {
        case: "a campaign read for an id nothing is stored under",
        shape: "ResourceNotFoundException",
        answer: call(
            &harness,
            REGION,
            "GET",
            "/campaigns/8f0c3b7e1a4d42f6b9e5c0a7d2341f69",
            &Value::Null,
        )
        .await,
    });

    refused
}

#[tokio::test]
async fn every_refusal_names_the_error_type_of_the_layer_that_answered_it() {
    for Refusal {
        case,
        shape,
        answer,
    } in refusals().await
    {
        assert!(
            (400..500).contains(&answer.status),
            "case {case:?}: expected a client-error status, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.error_code, shape,
            "case {case:?}: expected the error type {shape:?}, got {:?}",
            answer.error_type
        );
        // The error type a client reads is the whole value: this service's wire qualifies
        // it with nothing.
        assert_eq!(
            answer.error_type, shape,
            "case {case:?}: expected the type named bare, got {:?}",
            answer.error_type
        );
        // A refusal of the reading layer carries no payload either: no error shape in the
        // body and no clause.
        if shape == READING_LAYER_CODE {
            assert_eq!(
                answer.body,
                json!({}),
                "case {case:?}: expected the empty document that layer answers with, got {}",
                answer.body
            );
        } else {
            assert!(
                answer.body.get("message").is_some(),
                "case {case:?}: expected the weighing layer's clause, got {}",
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn the_tag_tiers_own_wire_code_is_what_its_refusals_name() {
    // The TAG tier answers wire codes that are the name of no shape this service's model
    // declares, and a client tells its refusals from the modelled front door's by exactly
    // that — so they keep the code their own producer wrote, the same split that leaves them
    // the media type their producer announced.
    let harness = router();
    let not_a_campaign = "arn:aws:connect-campaigns:us-east-1:000000000000:queue/0123456789ab";
    let refused = call(
        &harness,
        REGION,
        "GET",
        &format!(
            "/tags/{}",
            not_a_campaign.replace(':', "%3A").replace('/', "%2F")
        ),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, TAG_BAD_REQUEST_CODE),
        "case \"a tag read for an arn that is no campaign\": expected 400 \
         {TAG_BAD_REQUEST_CODE}, got {} {:?}",
        refused.status,
        refused.error_type
    );
    assert_eq!(
        refused.error_type, TAG_BAD_REQUEST_CODE,
        "case \"a tag read for an arn that is no campaign\": expected the code its own \
         producer wrote, got {:?}",
        refused.error_type
    );
}
