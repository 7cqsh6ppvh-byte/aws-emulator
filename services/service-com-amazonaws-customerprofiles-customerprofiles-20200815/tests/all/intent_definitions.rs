// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the intent-definition surface of a domain — `PutIntentDefinition`,
//! `GetIntentDefinition`, `DeleteIntentDefinition` — and for the catalog `ListIntentTypes`
//! publishes beside them.
//!
//! The rule under test: an intent definition is a resource of its Customer Profiles domain,
//! identified by the (`DomainName`, `IntentDomain`) pair. One write stores the WHOLE
//! configuration list the request carried ("Each request replaces the full set of intent
//! configurations"), mints the definition's ARN once, keeps `CreatedAt` and the tags of the
//! write that created it, moves `LastUpdatedAt`, and answers from the record it stored; the
//! reader reports that same record and reading changes nothing; a delete removes the
//! definition and nothing else. A list that configures one intent type twice or enables
//! none is refused `BadRequestException` (400) with nothing persisted, as is a write that
//! carries tags for a definition that already exists, and a domain — or an intent domain the
//! domain holds no definition for — that is not stored is `ResourceNotFoundException` (404).
//! `ListIntentTypes` publishes every intent type a definition can configure, grouped by
//! intent domain, and each published type is one a write accepts.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test harness,
//! in `tests/all/domain_profile_lifecycle.rs`.

use serde_json::{json, Value};
use std::collections::BTreeSet;

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::ops::types::INTENT_TYPE_VALUES;
use service_com_amazonaws_customerprofiles_customerprofiles_20200815::state::{
    ARN_SERVICE, INTENT_DOMAIN_DEFAULT, INTENT_TYPE_LAST_SEARCH_INTENT,
    INTENT_TYPE_PRICE_SENSITIVITY, INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY,
    INTENT_TYPE_WEB_SESSION_SUMMARY,
};

use crate::domain_profile_lifecycle::{error_code, error_message, Emulator};
use crate::resource_tagging::{arn, assert_no_content, expected, reported, tag, untag};

/// The region the test harness signs for, which is the region a minted ARN carries.
const REGION: &str = "us-east-1";

/// `PutIntentDefinition` over the wire:
/// `PUT /domains/{DomainName}/intents/{IntentDomain}`.
async fn put(emulator: &Emulator, domain: &str, intent_domain: &str, body: Value) -> (u16, Value) {
    emulator
        .send(
            "PUT",
            &format!("/domains/{domain}/intents/{intent_domain}"),
            Some(body),
        )
        .await
}

/// `GetIntentDefinition` over the wire:
/// `GET /domains/{DomainName}/intents/{IntentDomain}`.
async fn get(emulator: &Emulator, domain: &str, intent_domain: &str) -> (u16, Value) {
    emulator
        .send(
            "GET",
            &format!("/domains/{domain}/intents/{intent_domain}"),
            None,
        )
        .await
}

/// `DeleteIntentDefinition` over the wire:
/// `DELETE /domains/{DomainName}/intents/{IntentDomain}`.
async fn delete(emulator: &Emulator, domain: &str, intent_domain: &str) -> (u16, Value) {
    emulator
        .send(
            "DELETE",
            &format!("/domains/{domain}/intents/{intent_domain}"),
            None,
        )
        .await
}

/// `ListIntentTypes` over the wire: `GET /intent-types`, with the parameters the model binds
/// to the query string (`intent-domain`, `max-results`, `next-token`).
async fn list_types(
    emulator: &Emulator,
    intent_domain: Option<&str>,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> (u16, Value) {
    let mut query: Vec<String> = Vec::new();
    if let Some(domain) = intent_domain {
        query.push(format!("intent-domain={domain}"));
    }
    if let Some(max) = max_results {
        query.push(format!("max-results={max}"));
    }
    if let Some(token) = next_token {
        query.push(format!("next-token={token}"));
    }
    let path = if query.is_empty() {
        "/intent-types".to_string()
    } else {
        format!("/intent-types?{}", query.join("&"))
    };
    emulator.send("GET", &path, None).await
}

/// The `IntentConfig` union member that configures `intent_type`, as the union declares them
/// — each member is documented "The configuration of the `<INTENT_TYPE>` intent type"
/// (`smithy_query(query="shape", shape="IntentConfig")`), so the member name is the one way
/// a request names a type.
fn config_member(intent_type: &str) -> &'static str {
    match intent_type {
        INTENT_TYPE_PRICE_SENSITIVITY => "PriceSensitivityConfig",
        INTENT_TYPE_WEB_SESSION_SUMMARY => "WebSessionSummaryConfig",
        INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY => "UpgradeUpsellPropensityConfig",
        INTENT_TYPE_LAST_SEARCH_INTENT => "LastSearchIntentConfig",
        other => panic!("case {other:?}: not a published intent type"),
    }
}

/// One entry of a request's `Intents` list: the union member for `intent_type`, carrying the
/// one `@required` member every configuration declares.
fn config(intent_type: &str, enabled: bool) -> Value {
    json!({ config_member(intent_type): { "Enabled": enabled } })
}

/// The `Intents` list of a request, from (intent type, enabled) pairs.
fn intents(configured: &[(&str, bool)]) -> Value {
    Value::Array(
        configured
            .iter()
            .map(|(intent_type, enabled)| config(intent_type, *enabled))
            .collect(),
    )
}

/// The ARN the intent definition of `intent_domain` in `domain` is minted with: this
/// service's ARN namespace and the resource path the definition's own operations are bound
/// to.
fn expected_arn(domain: &str, intent_domain: &str) -> String {
    engine::emulator_arn(
        ARN_SERVICE,
        REGION,
        &format!("domains/{domain}/intents/{intent_domain}"),
    )
}

/// The intent types one catalog group reports, in the order it reported them.
fn listed_types(group: &Value) -> Vec<String> {
    group
        .get("Types")
        .and_then(Value::as_array)
        .map(|types| {
            types
                .iter()
                .map(|info| {
                    info.get("IntentType")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: a write stores the whole configuration list the request carried and the tags it
/// carried, mints the ARN once, and answers from the record it stored, so the reader reports
/// that same definition and reading it changes nothing.
#[tokio::test]
async fn a_written_intent_definition_reads_back_as_it_was_stored() {
    let emulator = Emulator::new();

    // The rows differ along what the rule generalises over: how many intent types the
    // definition configures, which of them are enabled, the order they are listed in, and
    // whether the write carries tags.
    let rows: Vec<(&str, &str, Value, Value)> = vec![
        (
            "one enabled type and no tags",
            "intentdom1",
            intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]),
            Value::Null,
        ),
        (
            "every published type, two of them disabled, with tags",
            "intentdom2",
            intents(&[
                (INTENT_TYPE_LAST_SEARCH_INTENT, true),
                (INTENT_TYPE_PRICE_SENSITIVITY, false),
                (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, false),
            ]),
            json!({ "team": "crm", "cost-center": "42" }),
        ),
        (
            "one enabled type beside a disabled one",
            "intentdom3",
            intents(&[
                (INTENT_TYPE_WEB_SESSION_SUMMARY, false),
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, true),
            ]),
            json!({ "team": "analytics" }),
        ),
    ];

    for (case, domain, configured, tags) in &rows {
        emulator.create_domain(domain, 90).await;

        let mut request = json!({ "Intents": configured.clone() });
        if !tags.is_null() {
            request["Tags"] = tags.clone();
        }
        let (status, written) = put(&emulator, domain, INTENT_DOMAIN_DEFAULT, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutIntentDefinition 200, got {status} {written:?}"
        );

        let arn = expected_arn(domain, INTENT_DOMAIN_DEFAULT);
        let expected_tags = if tags.is_null() { json!({}) } else { tags.clone() };
        for (member, expected_value) in [
            ("DomainName", json!(domain)),
            ("IntentDomain", json!(INTENT_DOMAIN_DEFAULT)),
            ("IntentDefinitionArn", json!(arn)),
            ("Intents", configured.clone()),
            ("Tags", expected_tags),
        ] {
            assert_eq!(
                written.get(member),
                Some(&expected_value),
                "case {case:?}: expected {member} = {expected_value:?}, got {:?}",
                written.get(member)
            );
        }
        // Both instants are generated by the write that created the definition, so they are
        // the same one until a later write moves `LastUpdatedAt`.
        let created_at = written.get("CreatedAt").cloned().unwrap_or(Value::Null);
        assert!(
            created_at.is_number(),
            "case {case:?}: expected a CreatedAt timestamp, got {created_at:?}"
        );
        assert_eq!(
            written.get("LastUpdatedAt"),
            Some(&created_at),
            "case {case:?}: expected the first write's LastUpdatedAt to be its CreatedAt \
             ({created_at:?}), got {:?}",
            written.get("LastUpdatedAt")
        );

        // The reader serves that same record.
        let (status, read) = get(&emulator, domain, INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetIntentDefinition 200, got {status} {read:?}"
        );
        for (member, expected_value) in [
            ("DomainName", json!(domain)),
            ("IntentDomain", json!(INTENT_DOMAIN_DEFAULT)),
            ("Intents", configured.clone()),
            ("CreatedAt", created_at.clone()),
            ("LastUpdatedAt", created_at.clone()),
        ] {
            assert_eq!(
                read.get(member),
                Some(&expected_value),
                "case {case:?}: expected the reader's {member} = {expected_value:?}, got {:?}",
                read.get(member)
            );
        }
        // The read's modelled members are exactly those five: the ARN and the tag map are
        // not members of this response, so they are not reported by it.
        for member in ["IntentDefinitionArn", "Tags"] {
            assert_eq!(
                read.get(member),
                None,
                "case {case:?}: expected no {member} from the reader, got {:?}",
                read.get(member)
            );
        }

        // A read reports, so a second one answers exactly the same.
        let (status, again) = get(&emulator, domain, INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            (status, &again),
            (200, &read),
            "case {case:?}: a read must not change what a later caller sees"
        );
    }
}

/// RULE: the (domain, intent domain) pair identifies one definition, so a second write
/// REPLACES its whole configuration list while keeping the ARN, the `CreatedAt` and the tags
/// of the write that created it, and only `LastUpdatedAt` moves.
#[tokio::test]
async fn a_second_write_replaces_the_configuration_set_and_keeps_the_identity() {
    let emulator = Emulator::new();
    emulator.create_domain("replacedom", 90).await;

    let first = intents(&[
        (INTENT_TYPE_PRICE_SENSITIVITY, true),
        (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
    ]);
    let (status, created) = put(
        &emulator,
        "replacedom",
        INTENT_DOMAIN_DEFAULT,
        json!({ "Intents": first.clone(), "Tags": { "team": "crm" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the creating write\": expected 200, got {status} {created:?}"
    );
    let created_at = created.get("CreatedAt").cloned().unwrap_or(Value::Null);

    // The rows are the ways a replacement differs from what is stored: fewer types, a type
    // the stored list did not configure, and the same types with their `Enabled` flipped.
    let rows: Vec<(&str, Value)> = vec![
        (
            "one type where two were stored",
            intents(&[(INTENT_TYPE_LAST_SEARCH_INTENT, true)]),
        ),
        (
            "a type the stored list did not configure",
            intents(&[
                (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, true),
                (INTENT_TYPE_LAST_SEARCH_INTENT, false),
            ]),
        ),
        (
            "the stored types with their flags flipped",
            intents(&[
                (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
                (INTENT_TYPE_PRICE_SENSITIVITY, false),
            ]),
        ),
    ];

    for (case, replacement) in &rows {
        let (status, written) = put(
            &emulator,
            "replacedom",
            INTENT_DOMAIN_DEFAULT,
            json!({ "Intents": replacement.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutIntentDefinition 200, got {status} {written:?}"
        );

        // The identity the first write minted is kept, and so are the tags it carried: an
        // update cannot change either.
        for (member, expected_value) in [
            (
                "IntentDefinitionArn",
                json!(expected_arn("replacedom", INTENT_DOMAIN_DEFAULT)),
            ),
            ("CreatedAt", created_at.clone()),
            ("Tags", json!({ "team": "crm" })),
        ] {
            assert_eq!(
                written.get(member),
                Some(&expected_value),
                "case {case:?}: expected the stored {member} = {expected_value:?}, got {:?}",
                written.get(member)
            );
        }
        // The list is replaced, not merged: nothing of the previous list survives.
        assert_eq!(
            written.get("Intents"),
            Some(replacement),
            "case {case:?}: expected the whole set replaced by {replacement:?}, got {:?}",
            written.get("Intents")
        );
        let last_updated_at = written.get("LastUpdatedAt").cloned().unwrap_or(Value::Null);
        assert!(
            last_updated_at.as_f64() >= created_at.as_f64(),
            "case {case:?}: expected LastUpdatedAt at or after CreatedAt ({created_at:?}), got \
             {last_updated_at:?}"
        );

        // The reader serves the replacement.
        let (status, read) = get(&emulator, "replacedom", INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            (status, read.get("Intents")),
            (200, Some(replacement)),
            "case {case:?}: expected the reader to serve the replacement, got {status} {read:?}"
        );
    }

    // "You can specify tags only when you create the intent definition."
    let (status, refused) = put(
        &emulator,
        "replacedom",
        INTENT_DOMAIN_DEFAULT,
        json!({ "Intents": first.clone(), "Tags": { "team": "analytics" } }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"tags on an update\": expected HTTP 400, got {status} {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "BadRequestException",
        "case \"tags on an update\": expected BadRequestException, got {refused:?}"
    );
    let expected_message = "You can specify tags only when you create the intent definition. \
                            To add or remove tags on an existing intent definition, use \
                            TagResource or UntagResource";
    assert_eq!(
        error_message(&refused),
        expected_message,
        "case \"tags on an update\": expected {expected_message:?}, got {:?}",
        error_message(&refused)
    );
    // The refused write changed nothing: the reader still serves the last replacement.
    let (status, read) = get(&emulator, "replacedom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        (status, read.get("Intents")),
        (200, rows.last().map(|(_, last)| last)),
        "case \"tags on an update\": the refused write must leave the stored list, got \
         {status} {read:?}"
    );
}

/// RULE: a configuration list that breaks a rule the modelled constraints do not express is
/// refused `BadRequestException` (400) and nothing is persisted — one intent type configured
/// twice, a list that enables none, and a tag key outside the bounds `TagKey` declares.
#[tokio::test]
async fn a_write_that_breaks_a_documented_rule_is_refused_and_persists_nothing() {
    let emulator = Emulator::new();

    // (case, the domain the write is addressed to, the request body, the expected sentence)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "the same intent type configured twice",
            "dupdom",
            json!({
                "Intents": intents(&[
                    (INTENT_TYPE_PRICE_SENSITIVITY, true),
                    (INTENT_TYPE_PRICE_SENSITIVITY, true),
                ]),
            }),
            "Each intent type can appear at most once. Intent type PRICE_SENSITIVITY appears \
             more than once"
                .to_string(),
        ),
        (
            "a repeat separated by another type, disagreeing on Enabled",
            "dupdom2",
            json!({
                "Intents": intents(&[
                    (INTENT_TYPE_LAST_SEARCH_INTENT, true),
                    (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
                    (INTENT_TYPE_LAST_SEARCH_INTENT, false),
                ]),
            }),
            "Each intent type can appear at most once. Intent type LAST_SEARCH_INTENT appears \
             more than once"
                .to_string(),
        ),
        (
            "one type, disabled",
            "offdom",
            json!({ "Intents": intents(&[(INTENT_TYPE_WEB_SESSION_SUMMARY, false)]) }),
            "At least one intent type must be enabled".to_string(),
        ),
        (
            "every type, all disabled",
            "offdom2",
            json!({
                "Intents": intents(&[
                    (INTENT_TYPE_PRICE_SENSITIVITY, false),
                    (INTENT_TYPE_WEB_SESSION_SUMMARY, false),
                    (INTENT_TYPE_UPGRADE_UPSELL_PROPENSITY, false),
                    (INTENT_TYPE_LAST_SEARCH_INTENT, false),
                ]),
            }),
            "At least one intent type must be enabled".to_string(),
        ),
    ];

    for (case, domain, request, expected_message) in &rows {
        emulator.create_domain(domain, 90).await;
        let (status, refused) =
            put(&emulator, domain, INTENT_DOMAIN_DEFAULT, request.clone()).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {refused:?}"
        );
        assert_eq!(
            error_message(&refused),
            *expected_message,
            "case {case:?}: expected {expected_message:?}, got {:?}",
            error_message(&refused)
        );

        // Nothing was persisted, so the reader holds no definition for the pair.
        let (status, read) = get(&emulator, domain, INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the refused write to persist nothing, got {status} {read:?}"
        );
    }

    // A tag key is the one half of a tag map the request boundary does not validate, so the
    // key shape's own constraints are what refuse these three.
    emulator.create_domain("tagkeydom", 90).await;
    let keys: Vec<(&str, String)> = vec![
        ("the reserved prefix", "aws:owner".to_string()),
        ("a character the pattern admits nowhere", "team name".to_string()),
        ("past the declared maximum length", "k".repeat(129)),
    ];
    for (case, key) in &keys {
        let (status, refused) = put(
            &emulator,
            "tagkeydom",
            INTENT_DOMAIN_DEFAULT,
            json!({
                "Intents": intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]),
                "Tags": { key.as_str(): "crm" },
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {refused:?}"
        );
        let (status, read) = get(&emulator, "tagkeydom", INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the refused write to persist nothing, got {status} {read:?}"
        );
    }

    // `IntentDomain` is an enumerated label, so a value outside the published set names no
    // intent domain at all and is refused before anything is stored — which is what bounds
    // the definitions one Customer Profiles domain can hold.
    emulator.create_domain("enumdom", 90).await;
    for (case, intent_domain) in [
        ("a value the enum does not declare", "CUSTOM"),
        ("the published value in another case", "default"),
    ] {
        let (status, refused) = put(
            &emulator,
            "enumdom",
            intent_domain,
            json!({ "Intents": intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]) }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for IntentDomain {intent_domain:?}, got {status} \
             {refused:?}"
        );
        let (status, read) = get(&emulator, "enumdom", intent_domain).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the reader to refuse the same label, got {status} {read:?}"
        );
    }
    let (status, read) = get(&emulator, "enumdom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        status, 404,
        "case \"the published label after a refused write\": expected nothing stored, got \
         {status} {read:?}"
    );
}

/// RULE: a reference to a resource that is not stored is `ResourceNotFoundException` (404),
/// worded for the resource that is missing — the Customer Profiles domain, or the intent
/// definition of an intent domain in it.
#[tokio::test]
async fn an_absent_domain_or_intent_definition_is_not_found() {
    let emulator = Emulator::new();
    emulator.create_domain("here", 90).await;

    let request = json!({ "Intents": intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]) });

    for (case, domain) in [
        ("a domain that was never created", "nowhere"),
        ("a domain whose name differs in case", "Here"),
    ] {
        for (operation, (status, refused)) in [
            (
                "PutIntentDefinition",
                put(&emulator, domain, INTENT_DOMAIN_DEFAULT, request.clone()).await,
            ),
            (
                "GetIntentDefinition",
                get(&emulator, domain, INTENT_DOMAIN_DEFAULT).await,
            ),
            (
                "DeleteIntentDefinition",
                delete(&emulator, domain, INTENT_DOMAIN_DEFAULT).await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {case:?}: expected {operation} 404, got {status} {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException from {operation}, got \
                 {refused:?}"
            );
            let expected_message = format!("Domain {domain} is not found");
            assert_eq!(
                error_message(&refused),
                expected_message,
                "case {case:?}: expected {expected_message:?} from {operation}, got {:?}",
                error_message(&refused)
            );
        }
    }

    // The domain exists and holds no definition: the refusal names the intent definition.
    for (operation, (status, refused)) in [
        (
            "GetIntentDefinition",
            get(&emulator, "here", INTENT_DOMAIN_DEFAULT).await,
        ),
        (
            "DeleteIntentDefinition",
            delete(&emulator, "here", INTENT_DOMAIN_DEFAULT).await,
        ),
    ] {
        assert_eq!(
            status, 404,
            "case \"a domain holding no definition\": expected {operation} 404, got {status} \
             {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "ResourceNotFoundException",
            "case \"a domain holding no definition\": expected ResourceNotFoundException from \
             {operation}, got {refused:?}"
        );
        let expected_message = format!("IntentDefinition {INTENT_DOMAIN_DEFAULT} is not found");
        assert_eq!(
            error_message(&refused),
            expected_message,
            "case \"a domain holding no definition\": expected {expected_message:?} from \
             {operation}, got {:?}",
            error_message(&refused)
        );
    }
}

/// RULE: a delete removes the definition it names and nothing else, so the reader no longer
/// reports it, a second delete has nothing left to remove, and another domain's definition
/// still reads back; a write after the delete creates the definition again, with its own
/// `CreatedAt`.
#[tokio::test]
async fn a_deleted_intent_definition_is_gone_and_its_siblings_remain() {
    let emulator = Emulator::new();
    emulator.create_domain("deldom", 90).await;
    emulator.create_domain("otherdom", 90).await;

    let deleted_list = intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]);
    let kept_list = intents(&[
        (INTENT_TYPE_WEB_SESSION_SUMMARY, true),
        (INTENT_TYPE_LAST_SEARCH_INTENT, false),
    ]);
    for (domain, list) in [("deldom", &deleted_list), ("otherdom", &kept_list)] {
        let (status, body) = put(
            &emulator,
            domain,
            INTENT_DOMAIN_DEFAULT,
            json!({ "Intents": list.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {domain:?}: expected PutIntentDefinition 200, got {status} {body:?}"
        );
    }

    let (status, removed) = delete(&emulator, "deldom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        status, 200,
        "case \"the delete\": expected DeleteIntentDefinition 200, got {status} {removed:?}"
    );

    let (status, read) = get(&emulator, "deldom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        status, 404,
        "case \"the deleted definition\": expected it absent, got {status} {read:?}"
    );
    let (status, refused) = delete(&emulator, "deldom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        status, 404,
        "case \"a second delete\": expected nothing left to remove, got {status} {refused:?}"
    );

    // The other domain's definition is a different resource and is untouched.
    let (status, kept) = get(&emulator, "otherdom", INTENT_DOMAIN_DEFAULT).await;
    assert_eq!(
        (status, kept.get("Intents")),
        (200, Some(&kept_list)),
        "case \"another domain\": expected its own definition untouched, got {status} {kept:?}"
    );

    // A write after the delete creates the definition again — a new record, with the ARN its
    // path always gives it.
    let (status, recreated) = put(
        &emulator,
        "deldom",
        INTENT_DOMAIN_DEFAULT,
        json!({ "Intents": kept_list.clone(), "Tags": { "team": "crm" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a write after the delete\": expected 200, got {status} {recreated:?}"
    );
    assert_eq!(
        recreated.get("IntentDefinitionArn").and_then(Value::as_str),
        Some(expected_arn("deldom", INTENT_DOMAIN_DEFAULT).as_str()),
        "case \"a write after the delete\": expected the definition's own ARN, got {:?}",
        recreated.get("IntentDefinitionArn")
    );
    assert_eq!(
        recreated.get("Tags"),
        Some(&json!({ "team": "crm" })),
        "case \"a write after the delete\": the write creates the definition, so it carries \
         its tags, got {:?}",
        recreated.get("Tags")
    );
}

/// RULE: `ListIntentTypes` publishes every intent type a definition can configure, grouped by
/// intent domain, and each published type is one a write accepts.
#[tokio::test]
async fn the_catalog_publishes_every_intent_type_a_definition_can_configure() {
    let emulator = Emulator::new();

    let (status, listed) = list_types(&emulator, None, None, None).await;
    assert_eq!(
        status, 200,
        "case \"one page\": expected ListIntentTypes 200, got {status} {listed:?}"
    );
    let groups = listed
        .get("Items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        groups.len(),
        1,
        "case \"the groups\": expected one group per published intent domain, got {listed:?}"
    );
    assert_eq!(
        groups[0].get("IntentDomain").and_then(Value::as_str),
        Some(INTENT_DOMAIN_DEFAULT),
        "case \"the group's domain\": expected {INTENT_DOMAIN_DEFAULT:?}, got {:?}",
        groups[0].get("IntentDomain")
    );
    assert_eq!(
        listed.get("NextToken"),
        None,
        "case \"one page\": expected no NextToken on the last page, got {:?}",
        listed.get("NextToken")
    );

    // The published types are the values the model's `IntentType` enum declares.
    let mut published: Vec<String> = INTENT_TYPE_VALUES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    published.sort();
    let mut reported_types = listed_types(&groups[0]);
    reported_types.sort();
    assert_eq!(
        reported_types, published,
        "case \"the listed types\": expected every published intent type exactly once, got \
         {reported_types:?}"
    );
    for info in groups[0]
        .get("Types")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let description = info.get("Description").and_then(Value::as_str);
        // `IntentTypeInfo$Description` is `@required` with `@length(1..1000)`.
        assert!(
            description.is_some_and(|text| (1..=1000).contains(&text.chars().count())),
            "case {:?}: expected a description inside the declared length, got {description:?}",
            info.get("IntentType")
        );
    }
    // Each type is published with its own description, so no entry carries another's: the
    // distinct count is the entry count.
    let descriptions: BTreeSet<String> = groups[0]
        .get("Types")
        .and_then(Value::as_array)
        .map(|types| {
            types
                .iter()
                .map(|info| {
                    info.get("Description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        descriptions.len(),
        reported_types.len(),
        "case \"the descriptions\": expected one distinct description per type, got \
         {descriptions:?}"
    );

    // Narrowing to the one published intent domain reports that same group, and a repeated
    // listing answers exactly the same: the catalog is a read.
    for (case, intent_domain, max_results) in [
        ("narrowed to the published domain", Some(INTENT_DOMAIN_DEFAULT), None),
        // Each published bound of `MaxResults` (range 10..100), which the whole catalog fits
        // inside either way.
        ("the smallest page the model admits", None, Some(10)),
        ("the largest page the model admits", None, Some(100)),
    ] {
        let (status, again) = list_types(&emulator, intent_domain, max_results, None).await;
        assert_eq!(
            (status, &again),
            (200, &listed),
            "case {case:?}: expected the same catalog, got {status} {again:?}"
        );
    }

    // One past each published bound is outside the member's declared range.
    for (case, max_results) in [("below the range", 9), ("above the range", 101)] {
        let (status, refused) = list_types(&emulator, None, Some(max_results), None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for MaxResults {max_results}, got {status} \
             {refused:?}"
        );
    }

    // Every type the catalog publishes is one a write accepts, and the definition reads back
    // configuring exactly it.
    for (index, intent_type) in reported_types.iter().enumerate() {
        let domain = format!("catalogdom{index}");
        emulator.create_domain(&domain, 90).await;
        let list = intents(&[(intent_type.as_str(), true)]);
        let (status, written) = put(
            &emulator,
            &domain,
            INTENT_DOMAIN_DEFAULT,
            json!({ "Intents": list.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {intent_type:?}: expected a write of the published type to succeed, got \
             {status} {written:?}"
        );
        let (status, read) = get(&emulator, &domain, INTENT_DOMAIN_DEFAULT).await;
        assert_eq!(
            (status, read.get("Intents")),
            (200, Some(&list)),
            "case {intent_type:?}: expected the definition to configure exactly it, got \
             {status} {read:?}"
        );
    }
}

/// RULE: an intent definition is addressed by the tagging trio through its own ARN, so the
/// tags a write created it with are what the report answers, a tag mutation changes that one
/// record, and a later write of the definition reports the tags the record now carries.
#[tokio::test]
async fn an_intent_definitions_tags_are_reached_through_its_arn() {
    let emulator = Emulator::new();
    emulator.create_domain("tagintent", 90).await;

    let list = intents(&[(INTENT_TYPE_PRICE_SENSITIVITY, true)]);
    let (status, written) = put(
        &emulator,
        "tagintent",
        INTENT_DOMAIN_DEFAULT,
        json!({ "Intents": list.clone(), "Tags": { "env": "dev" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the creating write\": expected 200, got {status} {written:?}"
    );
    let resource_arn = arn(&format!("domains/tagintent/intents/{INTENT_DOMAIN_DEFAULT}"));
    assert_eq!(
        written.get("IntentDefinitionArn").and_then(Value::as_str),
        Some(resource_arn.as_str()),
        "case \"the creating write\": expected the ARN the tagging trio addresses, got {:?}",
        written.get("IntentDefinitionArn")
    );

    assert_eq!(
        reported(&emulator, "the creating write", &resource_arn).await,
        expected(&[("env", "dev")]),
        "case \"the creating write\": expected the tags the write stored"
    );

    let (status, body) = tag(&emulator, &resource_arn, json!({ "team": "crm" })).await;
    assert_no_content("a tag", "TagResource", status, &body);
    assert_eq!(
        reported(&emulator, "a tag", &resource_arn).await,
        expected(&[("env", "dev"), ("team", "crm")]),
        "case \"a tag\": expected the appended key beside the stored one"
    );

    // A later write of the definition cannot carry tags, so it reports the map the tagging
    // surface left on the record.
    let (status, updated) = put(
        &emulator,
        "tagintent",
        INTENT_DOMAIN_DEFAULT,
        json!({ "Intents": intents(&[(INTENT_TYPE_LAST_SEARCH_INTENT, true)]) }),
    )
    .await;
    assert_eq!(
        (status, updated.get("Tags")),
        (200, Some(&json!({ "env": "dev", "team": "crm" }))),
        "case \"a write after a tag\": expected the record's tags, got {status} {updated:?}"
    );

    let (status, body) = untag(&emulator, &resource_arn, &["env"]).await;
    assert_no_content("an untag", "UntagResource", status, &body);
    assert_eq!(
        reported(&emulator, "an untag", &resource_arn).await,
        expected(&[("team", "crm")]),
        "case \"an untag\": expected exactly the named key removed"
    );
}
