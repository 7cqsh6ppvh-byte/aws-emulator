// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a detail read that asks for the insight's own CONTENT.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness and the baseline `CreateDomain` body come from
//! [`super::domain_lifecycle`], the detail request, the entity builder, the id builder, the
//! insight builder and the guidance assertion from [`super::insight_details`], and the
//! missing-resource pair from [`super::missing_resource_status`]; this suite adds no second
//! copy of any of them.
//!
//! The rule under test: `ShowHtmlContent` asks the service for the CONTENT of the insight a
//! read addresses, and the service holds content only for an insight it has raised — so a
//! read that asks for it has to resolve the insight the address names and is refused as the
//! missing resource otherwise, on the one status this service answers a missing resource on,
//! with that shape's own error code and its own fixed sentence. A read that does NOT ask for
//! that content reports on what its address resolved: it is answered 200 with the single
//! field the service states about an insight's details whichever well-formed id it names.
//! Which value the id carries decides nothing about either answer: the refusal names no part
//! of the request.
//!
//! So the assertions span a SET of inputs rather than one call, differing along what the rule
//! generalises over: the entity half (a domain holding an insight, a domain holding none, and
//! the account named both ways its optional `Value` allows), the id half (one raised with
//! detail fields, one raised with none, and five ids no insight was raised under — every
//! `GUID` group at its lowest digit, every group at its highest, hex digits in both cases,
//! one of the ordinary form this crate builds, and a raised id with its case changed), and
//! whether the read asks for the insight's content.
//!
//! The insights themselves are written into the store directly (through
//! [`super::domain_lifecycle::Emulator::store`]): the service RAISES an insight from what it
//! observes of a domain, so no wire call leaves one. Everything the rule is asserted ON is
//! read back through the wire.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::InsightDetailField;

use super::domain_lifecycle::{create_baseline, error_code, Emulator};
use super::insight_details::{
    describe_insight, domain_entity, guid, guidance, raise_on_domain, record, ACCOUNT_ENTITY_TYPE,
};
use super::missing_resource_status::assert_missing_resource;

/// The domain holding the insights the rows read.
const HELD: &str = "insight-content-held";

/// A second domain of the same account holding no insight at all.
const BARE: &str = "insight-content-bare";

/// The sentence the refusal carries, as the recorded wire answer for a detail read of an
/// insight the service holds none of words it: wholly fixed text, naming neither half of the
/// address.
const RESOURCE_NOT_FOUND: &str = "Resource not found";

/// The error code that refusal travels under.
const RESOURCE_NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// The id of the insight [`HELD`] holds WITH a detail field of its own.
fn detailed_id() -> String {
    guid("00000000d001")
}

/// The id of the insight [`HELD`] holds with NO detail field of its own.
fn bare_insight_id() -> String {
    guid("00000000d002")
}

/// The one detail field the detailed insight holds, so its view is told apart from the
/// guidance by what it reports.
fn stored_field() -> InsightDetailField {
    InsightDetailField {
        name: "Summary".to_string(),
        field_type: "text".to_string(),
        value: "Shard count on the hot data nodes is above the recommended ceiling.".to_string(),
        html_value: Some(
            "<p>Shard count on the hot data nodes is above the <b>recommended ceiling</b>.</p>"
                .to_string(),
        ),
    }
}

/// Ids no insight was raised under, differing along the shape of the id: every `GUID` group
/// at its lowest digit, every group at its highest, hex digits in both cases (the pattern
/// `^\p{XDigit}{8}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{12}$` admits either),
/// one of the ordinary form this crate builds, and the raised id with its case changed — an
/// id is the exact value the service handed out, so one differing in case names no insight.
fn unraised_ids() -> Vec<String> {
    vec![
        "00000000-0000-0000-0000-000000000000".to_string(),
        "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        "A1b2C3d4-E5f6-7a8b-9C0d-1e2F3a4B5c6D".to_string(),
        guid("00000000d0ff"),
        detailed_id().to_uppercase(),
    ]
}

/// Every entity this service resolves, as `(case, entity)`: both domains and the account
/// named both ways its optional `Value` allows.
fn resolvable_entities() -> Vec<(String, Value)> {
    vec![
        (format!("DomainName {HELD}"), domain_entity(HELD)),
        (format!("DomainName {BARE}"), domain_entity(BARE)),
        (
            "Account, unnamed".to_string(),
            json!({"Type": ACCOUNT_ENTITY_TYPE}),
        ),
        (
            "Account, named".to_string(),
            json!({"Type": ACCOUNT_ENTITY_TYPE, "Value": engine::emulator_account_id()}),
        ),
    ]
}

/// The request that asks for the insight's own content.
fn asking_for_content() -> Value {
    json!({"ShowHtmlContent": true})
}

/// The two ways a request asks for NO content of the insight itself: the member left out, and
/// answered `false`.
fn asking_for_no_content() -> Vec<Value> {
    vec![json!({}), json!({"ShowHtmlContent": false})]
}

/// An emulator holding [`HELD`] with two insights raised on it — one carrying a detail field,
/// one carrying none — and [`BARE`] holding none.
async fn given_domains() -> Emulator {
    let emulator = Emulator::new();
    create_baseline(&emulator, HELD).await;
    create_baseline(&emulator, BARE).await;
    raise_on_domain(
        &emulator,
        HELD,
        record(&detailed_id(), SystemTime::now(), vec![stored_field()]),
    );
    raise_on_domain(
        &emulator,
        HELD,
        record(&bare_insight_id(), SystemTime::now(), Vec::new()),
    );
    emulator
}

/// Whether `entity` reaches the insights of [`HELD`]: an insight is reported by the entity
/// that holds it, and the account holds every domain's.
fn reaches_held(entity: &Value) -> bool {
    entity["Type"] == ACCOUNT_ENTITY_TYPE || entity["Value"] == HELD
}

/// The `Name` of every field a detail read reported, in the order it reported them.
fn reported_names(answer: &super::domain_lifecycle::Answer) -> Vec<String> {
    answer.body["Fields"]
        .as_array()
        .map(|fields| {
            fields
                .iter()
                .map(|field| field["Name"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_content_read_of_an_insight_the_service_holds_none_of_is_the_missing_resource() {
    let emulator = given_domains().await;

    for (entity_case, entity) in resolvable_entities() {
        for unraised in unraised_ids() {
            let case = format!(
                "DescribeInsightDetails({entity_case}, {unraised}, {:?})",
                asking_for_content()
            );
            let answer =
                describe_insight(&emulator, entity.clone(), &unraised, asking_for_content()).await;
            assert_missing_resource(&answer, &case);
            // The shape's own code and its own sentence: the text is fixed, so it names
            // neither the entity nor the id the read addressed.
            assert_eq!(
                (
                    error_code(&answer).as_str(),
                    answer.body["message"].as_str(),
                ),
                (RESOURCE_NOT_FOUND_CODE, Some(RESOURCE_NOT_FOUND)),
                "case {case}: expected the missing-resource refusal, got {:?}",
                answer.body
            );
            assert!(
                answer.body["Fields"].is_null(),
                "case {case}: a refused read carries no detailed view, got {:?}",
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_content_read_of_an_insight_the_service_raised_still_reports_it() {
    let emulator = given_domains().await;

    // The other side of the rule: the content read is a read OF the insight, so the one the
    // service raised detail fields for is reported in full — and the one it raised none for
    // is answered the guidance rather than refused, the insight itself having resolved.
    for (entity_case, entity) in resolvable_entities() {
        let case = format!(
            "DescribeInsightDetails({entity_case}, {}, {:?})",
            detailed_id(),
            asking_for_content()
        );
        let answer = describe_insight(
            &emulator,
            entity.clone(),
            &detailed_id(),
            asking_for_content(),
        )
        .await;
        if !reaches_held(&entity) {
            // That entity holds no insight under the id, so the content read is refused.
            assert_missing_resource(&answer, &case);
            continue;
        }
        assert_eq!(
            answer.status, 200,
            "case {case}: expected the insight the address resolved to be reported, got {} \
             with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            reported_names(&answer),
            vec![stored_field().name],
            "case {case}: expected the insight's own stored field, got {:?}",
            answer.body
        );
        // Asking for the content is what picks the marked-up rendering of it.
        assert_eq!(
            answer.body["Fields"][0]["Value"].as_str(),
            stored_field().html_value.as_deref(),
            "case {case}: expected the marked-up rendering, got {:?}",
            answer.body
        );

        let bare_case = format!(
            "DescribeInsightDetails({entity_case}, {}, {:?})",
            bare_insight_id(),
            asking_for_content()
        );
        let bare = describe_insight(
            &emulator,
            entity.clone(),
            &bare_insight_id(),
            asking_for_content(),
        )
        .await;
        if reaches_held(&entity) {
            guidance(&bare, &bare_case);
        } else {
            assert_missing_resource(&bare, &bare_case);
        }
    }
}

#[tokio::test]
async fn a_read_that_asks_for_no_content_is_answered_whichever_id_it_names() {
    let emulator = given_domains().await;

    // The contrast that keeps the refusal to the read that asks for content: the same
    // addresses, read without asking for it, are answered the guidance.
    for (entity_case, entity) in resolvable_entities() {
        for unraised in unraised_ids() {
            for rendering in asking_for_no_content() {
                let case = format!(
                    "DescribeInsightDetails({entity_case}, {unraised}, {rendering:?})"
                );
                let answer =
                    describe_insight(&emulator, entity.clone(), &unraised, rendering).await;
                guidance(&answer, &case);
            }
        }
    }
}

#[tokio::test]
async fn a_content_read_of_an_entity_this_account_holds_nothing_for_names_neither_half() {
    let emulator = given_domains().await;

    // The entity half refuses on the same shape, with the same fixed sentence, whichever id
    // the read names and whether or not it asks for the insight's content: one refusal for
    // both halves of the address, so a caller cannot tell them apart.
    for absent in ["never-raised-here", "abc", "a-domain-name-at-its-upper-b"] {
        for insight_id in [detailed_id(), unraised_ids()[0].clone()] {
            for rendering in asking_for_no_content()
                .into_iter()
                .chain(std::iter::once(asking_for_content()))
            {
                let case = format!(
                    "DescribeInsightDetails(DomainName {absent:?}, {insight_id}, {rendering:?})"
                );
                let answer =
                    describe_insight(&emulator, domain_entity(absent), &insight_id, rendering)
                        .await;
                assert_missing_resource(&answer, &case);
                assert_eq!(
                    answer.body["message"].as_str(),
                    Some(RESOURCE_NOT_FOUND),
                    "case {case}: expected the one sentence both halves are refused with, got \
                     {:?}",
                    answer.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_content_read_with_a_malformed_insight_id_is_still_the_client_input_refusal() {
    let emulator = given_domains().await;

    // `InsightId` targets `GUID`, whose pattern is 8-4-4-4-12 hexadecimal groups: a value of
    // the right length that is no `GUID` is a malformed request, which the content read
    // refuses as such rather than as a missing resource — the two refusals are told apart by
    // the shape of the id, not by what the read asks for.
    for malformed in [
        "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz",
        "00000000:0000:0000:0000:000000000000",
        "0000000000000000000000000000000000000",
    ] {
        for rendering in asking_for_no_content()
            .into_iter()
            .chain(std::iter::once(asking_for_content()))
        {
            let case = format!(
                "DescribeInsightDetails(DomainName {HELD}, {malformed:?}, {rendering:?})"
            );
            let answer =
                describe_insight(&emulator, domain_entity(HELD), malformed, rendering).await;
            assert_eq!(
                (answer.status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case}: expected the client-input refusal, got {} with {:?}",
                answer.status,
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_refused_content_read_raised_no_insight_of_its_own() {
    let emulator = given_domains().await;

    for (_, entity) in resolvable_entities() {
        for unraised in unraised_ids() {
            describe_insight(&emulator, entity.clone(), &unraised, asking_for_content()).await;
        }
    }

    // A refused read is still a read: it holds the store as it was, so nothing it could not
    // resolve was minted to answer the next call with.
    let store = emulator.store();
    let guard = store.lock();
    assert!(
        guard.account_insights.is_empty(),
        "case the refused reads: expected no account insight to have been raised, got {:?}",
        guard.account_insights.keys().collect::<Vec<_>>()
    );
    for (name, domain) in &guard.domains {
        let held: Vec<String> = domain.insights.keys().cloned().collect();
        let mut raised = if name == HELD {
            vec![bare_insight_id(), detailed_id()]
        } else {
            Vec::new()
        };
        raised.sort();
        assert_eq!(
            held, raised,
            "case the store of {name:?}: expected only the insights that were raised, got \
             {held:?}"
        );
    }
}
