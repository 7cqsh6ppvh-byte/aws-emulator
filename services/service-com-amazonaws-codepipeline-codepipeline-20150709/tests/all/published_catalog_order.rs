// SPDX-License-Identifier: CC0-1.0

//! The ORDER `ListActionTypes` reports the action-type catalog in, over the wire the
//! service actually speaks (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: CodePipeline_20150709.ListActionTypes`).
//!
//! The rule under test: the listing reports the catalog the service PUBLISHES in the order
//! that catalog holds it, with the account's own registrations after it in id order — not
//! in an order derived from the `ActionTypeId` members. `ListActionTypes` is `@paginated`
//! with no sort member and neither the model nor the provider documentation states a
//! sequence, so the sequence is the catalog's own; the account's registrations are the
//! tail, which is also the only part of the order a delete can take an entry out of.
//!
//! What follows from that rule and is asserted here:
//!
//! * an owner filter reports that owner's SUBSEQUENCE of the one listing, so no filter
//!   re-orders anything;
//! * the order does not depend on the reader: it is the same on a second read and the same
//!   in another Region;
//! * paging reports the same sequence as a single page does, each entry exactly once;
//! * a cursor naming a registration the account DELETED between two pages resumes at the
//!   next registration in id order — the walk neither repeats nor skips an entry.
//!
//! The leading positions the service's own catalog is observed to publish (the corpus's
//! recorded `ListActionTypes` pages: `Source/AWS/S3`, `Invoke/AWS/Lambda` then
//! `Deploy/AWS/Lambda` for the `AWS` owner, `Test/ThirdParty/GhostInspector` for
//! `ThirdParty`) are one row each of the first table below, beside the owner whose page
//! publishes no documented lead.
//!
//! The per-entry detail each entry carries is `published_action_type_detail.rs`; the
//! filters, the cursor and the refusals are `action_type_catalog.rs`.

use serde_json::{json, Value};

use service_com_amazonaws_codepipeline_codepipeline_20150709::ops::list_action_types::MAX_ACTION_TYPES_PER_PAGE;

use crate::pipeline_lifecycle::Emulator;

/// The `(category, owner, provider, version)` of one action type, as a page reports it.
type Id = (String, String, String, String);

/// The same identity as a table row writes it.
type Lead = (&'static str, &'static str, &'static str, &'static str);

/// The `(category, owner, provider, version)` of every action type a page reports, in the
/// order it reports them.
fn ids(response: &Value) -> Vec<Id> {
    response["actionTypes"]
        .as_array()
        .unwrap_or_else(|| panic!("actionTypes is a list, got {response}"))
        .iter()
        .map(|action_type| {
            let id = &action_type["id"];
            let member = |name: &str| {
                id[name]
                    .as_str()
                    .unwrap_or_else(|| panic!("id.{name} is a string, got {action_type}"))
                    .to_string()
            };
            (
                member("category"),
                member("owner"),
                member("provider"),
                member("version"),
            )
        })
        .collect()
}

/// Every page of the listing in `region` for `body`, walked to the end through the cursor
/// the listing issues, concatenated in the order the pages reported them.
async fn walk(emulator: &Emulator, region: &str, body: &Value) -> Vec<Id> {
    let mut walked = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut page = body.clone();
        if let Some(token) = &token {
            page["nextToken"] = json!(token);
        }
        let response = emulator.ok_addressed(region, None, "ListActionTypes", &page).await;
        let reported = ids(&response);
        assert!(
            reported.len() <= MAX_ACTION_TYPES_PER_PAGE,
            "a page reports at most {MAX_ACTION_TYPES_PER_PAGE} action types, got {}",
            reported.len()
        );
        walked.extend(reported);
        token = response["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return walked;
        }
        assert!(
            walked.len() <= MAX_ACTION_TYPES_PER_PAGE * 100,
            "paging must terminate, got {} entries so far",
            walked.len()
        );
    }
}

/// Register one `Custom` action type of the account's, over the wire.
async fn register(emulator: &Emulator, provider: &str) {
    emulator
        .ok(
            "CreateCustomActionType",
            &json!({
                "category": "Build",
                "provider": provider,
                "version": "1",
                "inputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
                "outputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
            }),
        )
        .await;
}

/// RULE: every owner filter reports that owner's subsequence of the ONE listing, and the
/// page each owner publishes leads with the entry the published catalog leads it with.
#[tokio::test]
async fn each_owner_page_is_a_subsequence_of_the_one_listing_and_leads_where_the_catalog_does() {
    // (case, the owner filter, the leading ids that owner's page publishes). The two
    // documented leads are the ones the service's own recorded pages report; `Custom` is
    // the account's own registrations, whose lead is whichever id sorts first, so the row
    // claims none.
    let cases: [(&str, &str, &[Lead]); 3] = [
        (
            "the action types the service runs itself",
            "AWS",
            &[
                ("Source", "AWS", "S3", "1"),
                ("Invoke", "AWS", "Lambda", "1"),
                ("Deploy", "AWS", "Lambda", "1"),
            ],
        ),
        (
            "the partner integrations",
            "ThirdParty",
            &[("Test", "ThirdParty", "GhostInspector", "1")],
        ),
        ("the account's own registrations", "Custom", &[]),
    ];

    let emulator = Emulator::new();
    // Two registrations of the account's own, so the `Custom` page is a page of something
    // and the merged order is exercised rather than an empty list against an empty list.
    for provider in ["Zeta-Runner", "Alpha-Runner"] {
        register(&emulator, provider).await;
    }
    let whole = walk(&emulator, "us-east-1", &json!({})).await;

    for (case, owner, leads) in cases {
        let page = walk(&emulator, "us-east-1", &json!({"actionOwnerFilter": owner})).await;
        let expected: Vec<Id> = whole.iter().filter(|id| id.1 == owner).cloned().collect();
        assert!(
            !page.is_empty(),
            "case {case:?}: the catalog holds action types of this owner, got {whole:?}"
        );
        assert_eq!(
            page, expected,
            "case {case:?}: expected this owner's subsequence of the one listing, got {page:?}"
        );
        for (position, lead) in leads.iter().enumerate() {
            let reported = page.get(position).unwrap_or_else(|| {
                panic!("case {case:?}: the page reports position {position}, got {page:?}")
            });
            let lead = (
                lead.0.to_string(),
                lead.1.to_string(),
                lead.2.to_string(),
                lead.3.to_string(),
            );
            assert_eq!(
                *reported, lead,
                "case {case:?}: expected {lead:?} at position {position} of this owner's \
                 page, got {reported:?}"
            );
        }
    }

    // The order is the catalog's, so it is NOT the order the ids sort in: a listing that
    // re-sorted them would report the same set in a different sequence.
    let mut sorted = whole.clone();
    sorted.sort();
    assert_ne!(
        whole, sorted,
        "the published order is the catalog's own, not the ids' sort order, got {whole:?}"
    );
}

/// RULE (the same rule as an invariant): the order follows the CATALOG, not the reader — so
/// a second read, and a read in another Region, report the same sequence.
#[tokio::test]
async fn the_published_order_does_not_depend_on_the_reader() {
    let emulator = Emulator::new();
    register(&emulator, "Nightly-Runner").await;

    // The Region a read is signed for selects which registrations it can see, so the
    // sequence compared across Regions is the one the service publishes everywhere.
    let published = json!({"actionOwnerFilter": "AWS"});
    let first = walk(&emulator, "us-east-1", &published).await;
    let again = walk(&emulator, "us-east-1", &published).await;
    assert_eq!(
        first, again,
        "a second read reports the same sequence, got {again:?}"
    );
    for region in ["us-west-2", "eu-central-1", "ap-southeast-2"] {
        let elsewhere = walk(&emulator, region, &published).await;
        assert_eq!(
            elsewhere, first,
            "case {region:?}: the published catalog is the same sequence in every Region, \
             got {elsewhere:?}"
        );
    }
}

/// RULE: paging reports the same sequence a single page does — the account's registrations
/// after the published catalog, in id order — with every entry reported exactly once.
#[tokio::test]
async fn paging_reports_the_published_sequence_exactly_once() {
    let emulator = Emulator::new();
    // The published catalog alone, which fits in one page, read BEFORE any registration:
    // the prefix every later walk must still begin with.
    let published = walk(&emulator, "us-east-1", &json!({})).await;

    // Enough registrations that the walk crosses a page boundary, named so their id order
    // is not their creation order.
    let registered = MAX_ACTION_TYPES_PER_PAGE + 3;
    let mut providers: Vec<String> = (0..registered)
        .map(|index| format!("Runner-{:04}", registered - index))
        .collect();
    for provider in &providers {
        register(&emulator, provider).await;
    }
    providers.sort();

    let walked = walk(&emulator, "us-east-1", &json!({})).await;
    let expected: Vec<Id> = published
        .iter()
        .cloned()
        .chain(providers.iter().map(|provider| {
            (
                "Build".to_string(),
                "Custom".to_string(),
                provider.clone(),
                "1".to_string(),
            )
        }))
        .collect();
    assert_eq!(
        walked, expected,
        "expected the published catalog followed by the registrations in id order, got \
         {walked:?}"
    );
    let mut unique = walked.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        walked.len(),
        "the pages report each action type exactly once, got {walked:?}"
    );
}

/// RULE: a cursor names a POSITION in the order rather than an offset, so a walk whose
/// cursor names a registration the account deleted in between resumes at the next
/// registration in id order — reporting every entry that is still held exactly once, and
/// none of the first page's twice.
#[tokio::test]
async fn a_cursor_resumes_after_a_registration_deleted_between_two_pages() {
    let emulator = Emulator::new();
    let registered = MAX_ACTION_TYPES_PER_PAGE + 5;
    for index in 0..registered {
        register(&emulator, &format!("Runner-{index:04}")).await;
    }

    let first = emulator.ok("ListActionTypes", &json!({})).await;
    let first_ids = ids(&first);
    let token = first["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a full page carries a nextToken, got {first}"))
        .to_string();

    // The entry the cursor names is the one the next page would start at. Take it out of
    // the order, through the operation that does so.
    let resumed_without_delete = ids(&emulator.ok("ListActionTypes", &json!({"nextToken": token})).await);
    let next = resumed_without_delete
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the second page reports an entry, got {resumed_without_delete:?}"));
    assert_eq!(
        next.1, "Custom",
        "the cursor of this walk names one of the account's registrations, got {next:?}"
    );
    emulator
        .ok(
            "DeleteCustomActionType",
            &json!({"category": next.0, "provider": next.2, "version": next.3}),
        )
        .await;

    let second_ids = ids(&emulator.ok("ListActionTypes", &json!({"nextToken": token})).await);
    assert!(
        !second_ids.contains(&next),
        "the deleted registration is gone from the order, got {second_ids:?}"
    );
    assert_eq!(
        second_ids.first(),
        resumed_without_delete.get(1),
        "the page resumes at the entry after the deleted one, got {second_ids:?}"
    );
    for id in &second_ids {
        assert!(
            !first_ids.contains(id),
            "a resumed page repeats nothing the first page reported, got {id:?}"
        );
    }
    let whole = walk(&emulator, "us-east-1", &json!({})).await;
    let walked: Vec<Id> = first_ids
        .iter()
        .cloned()
        .chain(second_ids.iter().cloned())
        .collect();
    assert_eq!(
        walked.len(),
        whole.len(),
        "the two pages together report every action type still held once, got {walked:?} \
         against {whole:?}"
    );
}
