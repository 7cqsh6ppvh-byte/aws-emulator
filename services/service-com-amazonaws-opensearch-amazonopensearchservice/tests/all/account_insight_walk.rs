// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the walk a client takes over the insights of an ACCOUNT that holds
//! none: the listing, the detail read, and the two refusals a submission earns.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness and the baseline `CreateDomain` body come from
//! [`super::domain_lifecycle`], the listing from [`super::insights`], the detail read, the
//! entity builders and the guidance assertion from [`super::insight_details`], the
//! submission from [`super::insight_feedback`], the constraint report from
//! [`super::constraint_refusal_messages`] and the missing-resource pair from
//! [`super::missing_resource_status`]; this suite adds no second copy of any of them.
//!
//! The rule under test: `DescribeInsightDetails` REPORTS on the insight data an address
//! holds, so for a read that asks for no content of the insight itself only the ENTITY half
//! of that address is a requirement — an address whose
//! entity resolves is answered 200 with the `@required` `Fields`, EMPTY of stored content or
//! not, and that holds for the ACCOUNT entity exactly as it holds for a domain: an account
//! that simply holds no insight yet is handed the informational view, never told its address
//! names nothing. A read that asks for the insight's own content (`ShowHtmlContent`) needs
//! the id half as well, the service holding content only for an insight it has raised.
//! `InsightFeedback` ACTS on an existing insight instead, so it requires both
//! halves and accepts strictly fewer entity types: an entity type outside
//! `InsightFeedbackEntityType` is refused with that member's own constraint clause, and a
//! domain this account does not hold is the ONE missing resource.
//!
//! So the assertions span a SET of inputs rather than one call: the account entity named
//! both ways its optional `Value` allows, times four well-formed ids no insight was raised
//! under (every `GUID` group at its lowest digit, every group at its highest, hex digits in
//! both cases, and one of the ordinary form), times the three ways a request can answer
//! `ShowHtmlContent`; then every entity type a submission does not accept, and three domains
//! this account holds nothing for.
//!
//! Nothing is seeded: an insight is RAISED by the service observing a domain, so a client
//! meets a store that holds none, and that is the state this whole walk is answered in.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::ops::types::{
    INSIGHT_ENTITY_TYPE_VALUES, INSIGHT_FEEDBACK_ENTITY_TYPE_VALUES,
};

use super::constraint_refusal_messages::{clause, report, value_set};
use super::domain_lifecycle::{create_baseline, error_code, Emulator};
use super::insight_details::{
    describe_insight, domain_entity, guid, guidance, ACCOUNT_ENTITY_TYPE,
};
use super::insight_feedback::{feedback, submission};
use super::insights::{insights, list};
use super::missing_resource_status::assert_missing_resource;

/// A domain of the account, so the account holds a domain while holding no insight.
const HELD_DOMAIN: &str = "account-walk-domain";

/// Domains this account holds nothing for, their names at each end of `DomainName`'s
/// modelled length (3..28) and one never created.
const ABSENT: [&str; 3] = ["never-created-here", "abc", "a-domain-name-at-its-upper-b"];

/// The error code every refused input of this service travels under.
const VALIDATION: &str = "ValidationException";

/// The account entity, named both ways: `InsightEntity$Value` is optional, and for an
/// `Account` entity it is "the Amazon Web Services account ID" — of which this emulator
/// serves exactly the one every request is made for.
fn account_entities() -> Vec<Value> {
    vec![
        json!({"Type": ACCOUNT_ENTITY_TYPE}),
        json!({"Type": ACCOUNT_ENTITY_TYPE, "Value": engine::emulator_account_id()}),
    ]
}

/// Well-formed `GUID`s no insight was raised under. `InsightId` is `@length(36, 36)` with
/// pattern `^\p{XDigit}{8}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{12}$`, and
/// the rows differ along the shape of the id inside it: every group at its lowest digit,
/// every group at its highest, hex digits in both cases, and one of the ordinary form this
/// crate builds.
fn unraised_ids() -> Vec<String> {
    vec![
        "00000000-0000-0000-0000-000000000000".to_string(),
        "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        "A1b2C3d4-E5f6-7a8b-9C0d-1e2F3a4B5c6D".to_string(),
        guid("00000000ac01"),
    ]
}

/// The three ways a request can answer `ShowHtmlContent`, which decides whether the read is
/// of content the service holds for a raised insight: the two readings that ask for no such
/// content, and the one that does.
fn renderings() -> Vec<Value> {
    vec![
        json!({}),
        json!({"ShowHtmlContent": false}),
        json!({"ShowHtmlContent": true}),
    ]
}

/// An emulator holding one domain of the account and no insight at all.
async fn given_account() -> Emulator {
    let emulator = Emulator::new();
    create_baseline(&emulator, HELD_DOMAIN).await;
    emulator
}

/// Whether the store holds no insight at all: neither for the account nor on any domain.
///
/// Read the way a handler reaches the store, so a read that raised an insight to answer with
/// would be visible here even if the wire answer looked right.
fn holds_no_insight(emulator: &Emulator) -> bool {
    let store = emulator.store();
    let guard = store.lock();
    guard.account_insights.is_empty()
        && guard
            .domains
            .values()
            .all(|domain| domain.insights.is_empty())
}

#[tokio::test]
async fn an_account_holding_no_insight_lists_none_and_details_every_well_formed_id() {
    let emulator = given_account().await;

    for entity in account_entities() {
        assert!(
            INSIGHT_ENTITY_TYPE_VALUES.contains(&entity["Type"].as_str().unwrap_or_default()),
            "case {entity:?}: the row must name a modelled entity type"
        );
        // The listing of an account that holds no insight is the EMPTY set, answered 200.
        let case = format!("ListInsights({entity:?})");
        let listed = list(&emulator, json!({"Entity": entity.clone()})).await;
        assert_eq!(
            listed.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            listed.status, listed.body
        );
        assert!(
            insights(&listed, &case).is_empty(),
            "case {case}: expected the empty listing, got {:?}",
            listed.body
        );

        // And the detail read of any well-formed id of that account is answered 200 with the
        // required Fields — the informational view — where it asks for no content of the
        // insight itself, and refused as the missing resource where it does ask for that
        // content, the account having no insight the service raised any for.
        for insight_id in unraised_ids() {
            for rendering in renderings() {
                let case =
                    format!("DescribeInsightDetails({entity:?}, {insight_id}, {rendering:?})");
                let answer =
                    describe_insight(&emulator, entity.clone(), &insight_id, rendering.clone())
                        .await;
                if rendering["ShowHtmlContent"].as_bool() == Some(true) {
                    assert_missing_resource(&answer, &case);
                    continue;
                }
                assert_eq!(
                    answer.status, 200,
                    "case {case}: expected 200 with the required Fields, got {} with {:?}",
                    answer.status, answer.body
                );
                guidance(&answer, &case);
            }
        }
    }

    // The walk wrote nothing: a detail read reports, it does not raise the insight it found
    // no stored field for.
    assert!(
        holds_no_insight(&emulator),
        "case the whole walk: expected a detail read to store no insight"
    );
}

#[tokio::test]
async fn a_submission_refuses_the_entity_types_it_does_not_accept() {
    let emulator = given_account().await;
    let insight_id = unraised_ids()
        .first()
        .expect("the id table is not empty")
        .clone();

    // `InsightFeedbackEntityType` admits ONE value, so every other entity type a caller can
    // name is refused with that member's own constraint clause, naming the value sent and
    // the set the model declares. The rows differ along the shape of the type: the value a
    // LISTING entity resolves, that value in the wrong case, the accepted value in the wrong
    // case, and a type of no entity at all.
    assert!(
        !INSIGHT_FEEDBACK_ENTITY_TYPE_VALUES.contains(&ACCOUNT_ENTITY_TYPE)
            && INSIGHT_ENTITY_TYPE_VALUES.contains(&ACCOUNT_ENTITY_TYPE),
        "case the entity catalogs: expected Account to be a listing entity alone"
    );
    for not_accepted in [ACCOUNT_ENTITY_TYPE, "account", "DOMAINNAME", "Cluster"] {
        assert!(
            !INSIGHT_FEEDBACK_ENTITY_TYPE_VALUES.contains(&not_accepted),
            "case {not_accepted:?}: the row must name a type feedback does not accept"
        );
        // `InsightFeedbackEntity$Value` is `@required`, so every row carries one: what is
        // under test is the TYPE.
        let entity = json!({"Type": not_accepted, "Value": HELD_DOMAIN});
        let expected = report(&[clause(
            not_accepted,
            "entity.type",
            &value_set(INSIGHT_FEEDBACK_ENTITY_TYPE_VALUES),
        )]);
        let case = format!("InsightFeedback({entity:?})");
        let answer = feedback(
            &emulator,
            submission(entity.clone(), &insight_id, "Up", None),
        )
        .await;
        assert_eq!(
            (answer.status, error_code(&answer).as_str()),
            (400, VALIDATION),
            "case {case}: expected 400 {VALIDATION}, got {} with {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body["message"].as_str(),
            Some(expected.as_str()),
            "case {case}: expected {expected:?}, got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_submission_to_a_domain_this_account_does_not_hold_is_the_missing_resource() {
    let emulator = given_account().await;
    let insight_id = unraised_ids()
        .first()
        .expect("the id table is not empty")
        .clone();

    // The ENTITY half is a requirement of the submission too: a `DomainName` this account
    // holds no domain under leaves no insight to rate, which is the one missing resource
    // this service answers such an address with.
    for absent in ABSENT {
        let case = format!("InsightFeedback(DomainName {absent:?})");
        let answer = feedback(
            &emulator,
            submission(domain_entity(absent), &insight_id, "Up", None),
        )
        .await;
        assert_missing_resource(&answer, &case);
    }

    // And the domain the account DOES hold is past that half: what refuses the submission
    // there is the id half, the insight it names having never been raised — so the refusals
    // above are the entity's.
    let case = format!("InsightFeedback(DomainName {HELD_DOMAIN:?})");
    let answer = feedback(
        &emulator,
        submission(domain_entity(HELD_DOMAIN), &insight_id, "Up", None),
    )
    .await;
    assert_missing_resource(&answer, &case);
    assert!(
        holds_no_insight(&emulator),
        "case the refused submissions: expected a refused submission to record nothing"
    );
}
