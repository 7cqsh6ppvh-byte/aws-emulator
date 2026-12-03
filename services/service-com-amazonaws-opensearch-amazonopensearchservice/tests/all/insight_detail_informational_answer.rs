// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WHOLE answer a detail read gives an address whose entity
//! resolves a domain this account holds.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness and the baseline `CreateDomain` body come from
//! [`super::domain_lifecycle`], the detail request, the entity builder, the id builder, the
//! insight builder and the guidance field's own wording from [`super::insight_details`],
//! and the listing from [`super::insights`]; this suite adds no second copy of any of them.
//!
//! The rule under test: the insight id half of a detail read's address SELECTS which of the
//! addressed entity's insights to detail — it is no precondition of a read that asks for no
//! content of the insight itself. An address
//! whose entity resolves a domain this account holds is therefore answered HTTP 200 carrying
//! the `@required` `Fields` and NOTHING else: the detail fields the service raised under
//! that id where it raised any, and otherwise the single informational field the service
//! states about an insight's details. That answer is the same whichever id inside the
//! modelled `GUID` form the read names and whether or not
//! the domain's provisioning has settled, it carries no error of any kind, and a second read
//! answers it again — it reports, so it raises no insight to report on. A read that asks for
//! the insight's own content (`ShowHtmlContent`) is the contrast: the service holds content
//! for an insight it has raised, so that read is refused as the missing resource.
//!
//! What this suite adds beside its siblings (which assert WHICH half of an address refuses a
//! read, and that the guidance field carries the service's sentence) is the COMPLETE wire
//! answer of the informational read: the body's member set, each reported field's member
//! set, the absence of an error code, and that one single body answers the entire class of
//! addresses — so a read narrowed back to "the id must select a stored insight", or widened
//! into an answer carrying members AWS does not send, fails here.
//!
//! So the assertions span a SET of inputs rather than one call: two entities (a domain that
//! holds no insight at all, polled to the status a client waits for, and a domain still
//! inside its provisioning span that holds one insight under another id), five ids no
//! insight was raised under — every `GUID` group at its lowest digit, every group at its
//! highest, hex digits in both cases, one of the ordinary form this crate builds, and a
//! raised id with its case changed, which names no insight because an id is the exact value
//! the service handed out — in each of the two ways a request asks for no content of the
//! insight itself, beside the reading that does ask for it.
//!
//! The insights themselves are written into the store directly (through
//! [`super::domain_lifecycle::Emulator::store`]): the service RAISES an insight from what it
//! observes of a domain, so no wire call leaves one. Everything the rule is asserted ON is
//! read back through the wire.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::InsightDetailField;

use super::domain_lifecycle::{create_baseline, settled_domain, Answer, Emulator};
use super::insight_details::{
    describe_insight, domain_entity, guid, guidance, raise_on_domain, record,
};
use super::insights::{insights, list};
use super::missing_resource_status::assert_missing_resource;

/// The domain this account holds that holds NO insight at all, polled to the
/// `Created && !Processing` pair a client waits for before it reads insight detail.
const SETTLED: &str = "insight-answer-settled";

/// A second domain this account holds, left inside its provisioning span and holding one
/// insight of its own: whether the domain has settled decides nothing about how a detail
/// read of it is answered, and neither does the entity already holding an insight.
const PROVISIONING: &str = "insight-answer-new";

/// The id of the one insight raised on [`PROVISIONING`], carrying a detail field of its own
/// so its view is told apart from the informational one by what it reports.
fn raised_id() -> String {
    guid("00000000e001")
}

/// The one detail field that insight holds.
fn stored_field() -> InsightDetailField {
    InsightDetailField {
        name: "Summary".to_string(),
        field_type: "text".to_string(),
        value: "Shard count on the hot data nodes is above the recommended ceiling."
            .to_string(),
        html_value: None,
    }
}

/// Ids no insight was raised under, differing along the shape of the id: every `GUID` group
/// at its lowest digit, every group at its highest, hex digits in both cases (the pattern
/// `^\p{XDigit}{8}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{12}$` admits
/// either), one of the ordinary form this crate builds ids in, and the raised id with its
/// case changed — an id is the exact value the service handed out, so one differing in case
/// names no insight.
fn unselecting_ids() -> Vec<String> {
    vec![
        "00000000-0000-0000-0000-000000000000".to_string(),
        "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        "A1b2C3d4-E5f6-7a8b-9C0d-1e2F3a4B5c6D".to_string(),
        guid("00000000e0ff"),
        raised_id().to_uppercase(),
    ]
}

/// The two ways a request asks for NO content of the insight itself: `ShowHtmlContent` left
/// out, and answered `false`. Either way the read reports on what its address resolved
/// rather than on content the service holds for a raised insight.
fn renderings() -> Vec<Value> {
    vec![json!({}), json!({"ShowHtmlContent": false})]
}

/// The one way a request asks for the insight's own content, which makes the id half a
/// requirement of the read.
fn asking_for_content() -> Value {
    json!({"ShowHtmlContent": true})
}

/// An emulator holding both domains above, one settled and holding nothing, one still
/// provisioning and holding the raised insight.
async fn given_domains() -> Emulator {
    let emulator = Emulator::new();
    create_baseline(&emulator, SETTLED).await;
    // The precondition a client polls for, waited for by looking again rather than by
    // sleeping out the span, so no case depends on how fast the host runs.
    let settled = settled_domain(&emulator, SETTLED).await;
    assert_eq!(
        settled["Created"].as_bool(),
        Some(true),
        "case {SETTLED}: expected the settled domain to report itself created, got {settled:?}"
    );
    create_baseline(&emulator, PROVISIONING).await;
    raise_on_domain(
        &emulator,
        PROVISIONING,
        record(&raised_id(), SystemTime::now(), vec![stored_field()]),
    );
    emulator
}

/// The entities every row below reads, as `(case, entity)`.
fn entities() -> Vec<(String, Value)> {
    vec![
        (format!("DomainName {SETTLED}"), domain_entity(SETTLED)),
        (
            format!("DomainName {PROVISIONING}"),
            domain_entity(PROVISIONING),
        ),
    ]
}

/// The member names of a JSON object, sorted, or the empty list where `value` is no object.
fn members(value: &Value) -> Vec<String> {
    let mut named: Vec<String> = value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    named.sort();
    named
}

/// Assert `answer` is the informational answer in FULL: the success status, no error of any
/// kind, exactly the one output member the model declares, and exactly the three members
/// `InsightField` declares on the one field it carries.
///
/// The field's own name, type and sentence are asserted through the crate's one statement of
/// them ([`super::insight_details::guidance`]), so this suite pins none of its own.
fn assert_whole_informational_answer(answer: &Answer, case: &str) {
    let reported = guidance(answer, case);
    assert!(
        answer.error.is_none(),
        "case {case}: expected no error code on an answered read, got {:?}",
        answer.error
    );
    // `DescribeInsightDetailsResponse` declares the single member `Fields`
    // (`smithy_query(query="operation", operation="DescribeInsightDetails")`), so a body
    // carrying anything else is not the answer AWS sends.
    assert_eq!(
        members(&answer.body),
        vec!["Fields".to_string()],
        "case {case}: expected the one output member, got {:?}",
        answer.body
    );
    // `InsightField` declares exactly `Name`, `Type` and `Value`, all three `@required`
    // (`smithy_query(query="shape", shape="InsightField")`).
    for field in &reported {
        assert_eq!(
            members(field),
            vec![
                "Name".to_string(),
                "Type".to_string(),
                "Value".to_string()
            ],
            "case {case}: expected the three members of a detail field, got {field:?}"
        );
    }
}

#[tokio::test]
async fn an_id_that_selects_no_insight_of_a_domain_this_account_holds_is_answered_in_full() {
    let emulator = given_domains().await;

    // ONE body answers the whole class: it is read off the first row and every later row is
    // asserted to equal it, so the rule — the answer does not depend on which well-formed id
    // the read names, on which domain of this account holds it, or on the rendering asked
    // for — is what fails if any row diverges.
    let mut stated: Option<Value> = None;
    for (entity_case, entity) in entities() {
        for unselecting in unselecting_ids() {
            assert_ne!(
                unselecting,
                raised_id(),
                "case {entity_case}: the row must name an id no insight was raised under"
            );
            for rendering in renderings() {
                let case = format!(
                    "DescribeInsightDetails({entity_case}, {unselecting}, {rendering:?})"
                );
                let answer =
                    describe_insight(&emulator, entity.clone(), &unselecting, rendering.clone())
                        .await;
                assert_whole_informational_answer(&answer, &case);
                match &stated {
                    None => stated = Some(answer.body.clone()),
                    Some(first) => assert_eq!(
                        &answer.body, first,
                        "case {case}: expected the one informational answer every such \
                         address is given, got {:?}",
                        answer.body
                    ),
                }

                // It REPORTS: the same request is answered the same way again.
                let again =
                    describe_insight(&emulator, entity.clone(), &unselecting, rendering).await;
                assert_eq!(
                    again.body, answer.body,
                    "case {case}(twice): expected the same answer, got {:?}",
                    again.body
                );
            }
        }
    }
    assert!(
        stated.is_some(),
        "case the whole table: the table must drive at least one read"
    );

    // The contrast, over the same table: a read that asks for the insight's own content is
    // refused the insight no address raised one under, so the informational answer above is
    // the answer to a read that asks for no such content rather than to every read.
    for (entity_case, entity) in entities() {
        for unselecting in unselecting_ids() {
            let case = format!(
                "DescribeInsightDetails({entity_case}, {unselecting}, {:?})",
                asking_for_content()
            );
            let answer = describe_insight(
                &emulator,
                entity.clone(),
                &unselecting,
                asking_for_content(),
            )
            .await;
            assert_missing_resource(&answer, &case);
        }
    }
}

#[tokio::test]
async fn the_id_half_still_selects_the_insight_the_service_raised_under_it() {
    let emulator = given_domains().await;

    // The other side of the rule, which keeps it from degenerating into one fixed answer: the
    // id SELECTS, so an id an insight WAS raised under details that insight's own stored
    // fields — from the entity that holds it, in every rendering, the one asking for the
    // insight's own content included, since that insight was raised.
    for rendering in renderings()
        .into_iter()
        .chain(std::iter::once(asking_for_content()))
    {
        let case = format!("DescribeInsightDetails({PROVISIONING}, the raised id, {rendering:?})");
        let answer = describe_insight(
            &emulator,
            domain_entity(PROVISIONING),
            &raised_id(),
            rendering,
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let reported: Vec<&str> = answer.body["Fields"]
            .as_array()
            .map(|fields| {
                fields
                    .iter()
                    .map(|field| field["Name"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        let expected = stored_field().name;
        assert_eq!(
            reported,
            vec![expected.as_str()],
            "case {case}: expected the insight's own stored field, got {reported:?}"
        );
    }

    // And the SAME id read against the other domain of this account selects nothing there —
    // an insight is detailed by the entity that holds it — so that read is the informational
    // answer instead.
    let case = format!("DescribeInsightDetails({SETTLED}, the raised id)");
    let elsewhere = describe_insight(
        &emulator,
        domain_entity(SETTLED),
        &raised_id(),
        json!({}),
    )
    .await;
    assert_whole_informational_answer(&elsewhere, &case);
}

#[tokio::test]
async fn the_informational_answer_raises_no_insight_of_its_own() {
    let emulator = given_domains().await;

    // What each entity holds before the reads, read off the wire.
    let mut before: Vec<(String, Vec<String>)> = Vec::new();
    for (entity_case, entity) in entities() {
        let answer = list(&emulator, json!({"Entity": entity})).await;
        before.push((
            entity_case.clone(),
            listed_ids(&answer, &format!("ListInsights({entity_case})")),
        ));
    }

    for (_, entity) in entities() {
        for unselecting in unselecting_ids() {
            describe_insight(&emulator, entity.clone(), &unselecting, json!({})).await;
        }
    }

    // A detail read REPORTS: an id it answered the informational field for is not an insight
    // it raised, so every entity holds exactly what it held.
    for ((entity_case, held), (_, entity)) in before.iter().zip(entities()) {
        let case = format!("ListInsights({entity_case}) after the reads");
        let answer = list(&emulator, json!({"Entity": entity})).await;
        assert_eq!(
            &listed_ids(&answer, &case),
            held,
            "case {case}: expected the insights that were raised, got {:?}",
            answer.body
        );
    }

    // And the store itself holds no insight the reads invented, read the way a handler reads
    // it — so an answer that looked right could not have been backed by a record a read put
    // there.
    let store = emulator.store();
    let guard = store.lock();
    assert!(
        guard.account_insights.is_empty(),
        "case the whole table: expected a detail read to raise no account insight, got {:?}",
        guard.account_insights.keys().collect::<Vec<_>>()
    );
    for (name, domain) in &guard.domains {
        let held: Vec<String> = domain.insights.keys().cloned().collect();
        let raised: Vec<String> = if name == PROVISIONING {
            vec![raised_id()]
        } else {
            Vec::new()
        };
        assert_eq!(
            held, raised,
            "case the store of {name:?}: expected only the insights that were raised, got \
             {held:?}"
        );
    }
}

/// The `InsightId` of every insight a listing reports, in the order it reports them.
fn listed_ids(answer: &Answer, case: &str) -> Vec<String> {
    insights(answer, case)
        .iter()
        .map(|insight| insight["InsightId"].as_str().unwrap_or_default().to_owned())
        .collect()
}
